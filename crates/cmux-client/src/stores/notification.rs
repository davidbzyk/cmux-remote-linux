//! The notification inbox: the port of `Stores/NotificationStore.swift`. Logic only; the
//! inbox view and desktop banners arrive with M5.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use cmux_proto::{NotificationRecord, PushFrame, inbox, tally};

use crate::util::{ChangeNotifier, lock};

/// The most records the inbox keeps; older ones are evicted.
pub const NOTIFICATION_LIMIT: usize = 200;

/// Whether a new record may raise a desktop banner: Swift's `NotificationDeliveryPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationDeliveryPolicy {
    /// Inbox only.
    #[default]
    InboxOnly,
    /// An agent is waiting for the user.
    UserInputRequired,
    /// The user asked for a test notification.
    UserInitiatedTest,
}

impl NotificationDeliveryPolicy {
    /// Whether this policy raises a banner.
    pub fn should_post_local_notification(self) -> bool {
        !matches!(self, NotificationDeliveryPolicy::InboxOnly)
    }

    /// The policy for an event: user input required when the event asks for input.
    pub fn for_event(event: &cmux_proto::EventFrame) -> Self {
        if inbox::requires_user_input(event) {
            NotificationDeliveryPolicy::UserInputRequired
        } else {
            NotificationDeliveryPolicy::InboxOnly
        }
    }
}

/// What the inbox shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationState {
    /// Records, newest first, at most [`NOTIFICATION_LIMIT`].
    pub items: Vec<NotificationRecord>,
    /// Whether new records may raise banners.
    pub local_notifications_enabled: bool,
    /// Unread records per workspace; workspaces with none are absent.
    pub unread_by_workspace: HashMap<String, usize>,
    /// Total unread records.
    pub unread_count: usize,
}

impl Default for NotificationState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            local_notifications_enabled: true,
            unread_by_workspace: HashMap::new(),
            unread_count: 0,
        }
    }
}

/// Called for a record that should raise a banner.
pub type NewNotificationHandler = Arc<dyn Fn(&NotificationRecord) + Send + Sync>;

#[derive(Default)]
struct Internal {
    state: NotificationState,
    read_ids: HashSet<String>,
    seen_ids: HashSet<String>,
}

impl Internal {
    fn recompute_unread(&mut self) {
        self.state.unread_by_workspace = tally::unread_counts(&self.state.items, &self.read_ids);
        self.state.unread_count = self.state.unread_by_workspace.values().sum();
    }
}

/// The notification inbox.
#[derive(Clone)]
pub struct NotificationStore {
    inner: Arc<Inner>,
}

struct Inner {
    notifier: ChangeNotifier,
    internal: Mutex<Internal>,
    on_new: Mutex<Option<NewNotificationHandler>>,
}

impl std::fmt::Debug for NotificationStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let internal = lock(&self.inner.internal);
        f.debug_struct("NotificationStore")
            .field("items", &internal.state.items.len())
            .field("unread_count", &internal.state.unread_count)
            .finish_non_exhaustive()
    }
}

impl NotificationStore {
    /// An empty inbox that reports changes to `notifier`.
    pub fn new(notifier: ChangeNotifier) -> Self {
        Self {
            inner: Arc::new(Inner {
                notifier,
                internal: Mutex::new(Internal::default()),
                on_new: Mutex::new(None),
            }),
        }
    }

    /// A copy of the inbox state.
    pub fn snapshot(&self) -> NotificationState {
        lock(&self.inner.internal).state.clone()
    }

    /// Reads the inbox state without copying it.
    pub fn read<R>(&self, f: impl FnOnce(&NotificationState) -> R) -> R {
        f(&lock(&self.inner.internal).state)
    }

    /// Sets the banner callback, Swift's `onNew`.
    pub fn set_on_new(&self, handler: impl Fn(&NotificationRecord) + Send + Sync + 'static) {
        *lock(&self.inner.on_new) = Some(Arc::new(handler));
    }

    /// Turns banners on or off.
    pub fn set_local_notifications_enabled(&self, enabled: bool) {
        lock(&self.inner.internal).state.local_notifications_enabled = enabled;
        self.inner.notifier.notify();
    }

    /// Adds a record at the top of the inbox. The banner callback runs only for an id not
    /// seen before, while banners are enabled, and when `policy` raises banners.
    pub fn append(&self, record: NotificationRecord, policy: NotificationDeliveryPolicy) {
        let banner = {
            let mut internal = lock(&self.inner.internal);
            let is_new = internal.seen_ids.insert(record.id.clone());
            internal.state.items.insert(0, record.clone());
            if internal.state.items.len() > NOTIFICATION_LIMIT {
                let evicted = internal.state.items.split_off(NOTIFICATION_LIMIT);
                // Swift forgets every evicted id, even one a newer record still carries, so
                // that record turns unread again and its id raises a second banner. Forget
                // only ids no kept record uses (see "Swift bugs fixed in the port").
                let kept: HashSet<&str> =
                    internal.state.items.iter().map(|r| r.id.as_str()).collect();
                let forgotten: Vec<String> = evicted
                    .into_iter()
                    .map(|r| r.id)
                    .filter(|id| !kept.contains(id.as_str()))
                    .collect();
                for id in &forgotten {
                    internal.seen_ids.remove(id);
                    internal.read_ids.remove(id);
                }
            }
            internal.recompute_unread();
            is_new
                && internal.state.local_notifications_enabled
                && policy.should_post_local_notification()
        };
        self.inner.notifier.notify();
        if banner {
            let handler = lock(&self.inner.on_new).clone();
            if let Some(handler) = handler {
                handler(&record);
            }
        }
    }

    /// Marks every current record of a workspace read, when the user opens it.
    pub fn mark_workspace_seen(&self, workspace_id: &str) {
        {
            let mut internal = lock(&self.inner.internal);
            let ids = tally::ids_in_workspace(&internal.state.items, workspace_id);
            internal.read_ids.extend(ids);
            internal.recompute_unread();
        }
        self.inner.notifier.notify();
    }

    /// Marks every record read.
    pub fn mark_all_read(&self) {
        {
            let mut internal = lock(&self.inner.internal);
            let ids: Vec<String> = internal.state.items.iter().map(|r| r.id.clone()).collect();
            internal.read_ids.extend(ids);
            internal.recompute_unread();
        }
        self.inner.notifier.notify();
    }

    /// Adds the inbox record for an event frame, if it is one. Other frames are ignored.
    pub fn ingest(&self, frame: &PushFrame) {
        let PushFrame::Event(event) = frame else {
            return;
        };
        let record = inbox::record_from_event(event, super::now_unix(), || {
            uuid::Uuid::new_v4().to_string().to_uppercase()
        });
        if let Some(record) = record {
            self.append(record, NotificationDeliveryPolicy::for_event(event));
        }
    }
}

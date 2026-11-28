# Specs

Every pull request after the baseline starts with a short spec in this folder, named
`NNNN-short-slug.md` (for example `0001-cmux-term-parser.md`). Keep it to one screen:

- **Goal**: what the change makes possible, in one or two sentences.
- **Swift source**: the files at the pinned upstream commit that define the behavior (see
  `docs/porting-map.md`).
- **Behavior**: the rules being ported, including edge cases and anything the Swift code does
  that this port changes on purpose.
- **Tests**: which Swift tests are ported and which new tests cover the divergences.
- **Out of scope**: what waits for a later milestone.

The spec is the reviewer's checklist. When the code and the spec disagree, fix one of them in
the same pull request.

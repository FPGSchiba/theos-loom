# loom-plan

Loom's library for the planning repo: it reads the repo into typed models, checks it, resolves
directives by layer and generates the JSON schemas of the front-matter types. The design is in
[`docs/specs/phases/P01-planning-repo-model.md`](../../docs/specs/phases/P01-planning-repo-model.md)
(the tree is §5.1). The command line is `loom plan check` and `loom plan schemas`, see
[`crates/loom/README.md`](../loom/README.md).

## What it reads

The tree of the BMad PO agent (initiatives, epics, stories, `tickets.toml`, plan files, `_state`
mirrors) plus Loom's own keys and files. A sketch:

```text
loom.toml                      project settings (format = 1)
vision.md  directives/project.md  decisions/NNNN-<slug>.md
components/<id>/
  component.toml
  directives/engineering.md, design.md
  <initiative-folder>/
    <initiative>.md
    tickets/
      tickets.toml
      <epic-folder>/<epic>.md, tickets/<stories, spikes, bugs, plans>, tickets.toml
  backlog/                     bugs and stories outside an epic
_state/<component>/<epic-key or backlog>.toml
_state/<component>/component.toml        the component's status (active, or paused by causes)
```

Unknown front-matter and settings keys are errors that name the file and the key.

## API

- `read(root: &Path) -> Result<PlanningRepo, ReadError>`: reads the repo. A file that does not
  parse becomes a finding in `PlanningRepo::read_findings`; only a `root` that is not a directory
  is an error.
- `check(&PlanningRepo) -> Vec<Finding>`: the read findings plus every check rule, errors first,
  then by path and line. `check` fails (in the CLI) on any `Severity::Error`; notes never fail it.
- `PlanningRepo`: the read repo (components, initiatives, epics, stories, directive files,
  decisions, state mirrors).
- `PlanningRepo::directives_for(component) -> Vec<ResolvedDirective>`: project engineering,
  project design, component engineering, component design, each in file order, each with its
  `Layer`. A directive marked `Contradicts:` is still returned (with `contradicts` set).
- `DependencyGraph::of(&PlanningRepo)`: the graph of epics and stories (`nodes`, `waits_for`,
  `path_of`, `cycles`).
- `mirror::render(items, repo) -> BTreeMap<String, String>`: renders the `_state/` mirror files
  (path to content) from a snapshot of item states. It renders only items still in the repo, and
  only the repo's project. It is deterministic: the same input gives the same files.
  `loom`'s state sync writes them.
- `mirror::render_components(components, repo) -> BTreeMap<String, String>`: renders
  `_state/<component>/component.toml` for each snapshot whose component folder exists in the repo.
  `PlanningRepo::component_mirrors` holds the files read; they are no epic mirrors.
- `schema::schemas()` and `schema::write_schemas(dir)`: the schemas, see below.

## Check rules

A finding has a severity (`error` or `note`), a rule, a path, an optional line and a message.
`epic-incomplete`, `story-without-acs` and `missing-key` are errors when the item is ready
(`loom: ready`, itself or through its epic) and notes otherwise. The other rules are always errors.

| Rule | Reports |
| --- | --- |
| `parse` | A typed file that does not parse. |
| `unknown-key` | A key the model does not know. |
| `layout` | A path or file shape the tree does not allow. |
| `drift` | A story file and its `tickets.toml` entry disagree on `key`, `loom` or `needs`. |
| `broken-reference` | An `after`, `needs`, `covers`, `parent`, plan `ticket`, `_state` path or `Contradicts:` mark that names something that does not exist. |
| `cycle` | A cycle in the dependency graph, naming every member. |
| `duplicate-id` | Two things with one id: table rows, `key`s, criteria, decision numbers, directive names in a file. |
| `directive-contradiction` | A component directive marked as contradicting a project directive. |
| `unnamed-directive` | A directive without a bold name. |
| `epic-incomplete` | An epic without goal, scope or requirement line. An epic without stories is valid. |
| `story-without-acs` | A story, spike or bug without numbered criteria. |
| `missing-key` | An epic or story without a `key`. |
| `bad-path-pattern` | A `spec_path` or `plan_path` with an unknown placeholder, an unclosed `{`, or an absolute or `..` result. |

## Paths, brief and keys (the workflow kit, phase P04)

- `paths`: the design and plan path patterns of a story. `spec_path` and `plan_path` of a
  `component.toml` are repo-relative patterns with the placeholders `{key}`, `{slug}` (the story
  file's stem without `story-`, `spike-` or `bug-`) and `{story}` (`{key}-{slug}`). Defaults:
  `DEFAULT_SPEC_PATH` = `docs/specs/stories/{story}.md`, `DEFAULT_PLAN_PATH` =
  `docs/plans/{story}.md`. `expand(pattern, key, slug)` fails on an unknown placeholder, an
  unclosed `{`, an absolute result or a `..` component (`PathPatternError`).
- `brief::for_story(repo, key, role)` builds the `loom_core::kit::Brief` of a refiner or
  implementer: the story's key, title, file and numbered criteria, and the design and plan paths of
  its component. `brief::for_slicer(repo, epic_key, output_dir)` builds a slicer's. `BriefError`
  names an unknown story or epic, a story without a file with numbered criteria, the slicer role
  given to `for_story`, and a bad path pattern.
- `keys::assign(repo_root) -> Vec<Assigned>` gives every story file without a `key` the next free
  key of its epic's prefix (one above the highest number of that prefix in the project, counting
  the keys given earlier in the call) and `origin: sliced`, as the last two lines of its front
  matter; nothing else in the file changes. It is all or nothing: when an epic has no key, or a key
  whose number cannot be counted from, or a file has no front matter, nothing is written
  (`KeysError`). A new story outside an epic is skipped with a warning.

- `copy`: the planning copy a worker gets (P05). `copy::files_for(repo, role, key)` lists the
  repo-relative files a refiner or implementer may read (the story, its plan file, its epic, the
  directives, the vision and `canon/`); `copy::copy_into(root, files, dest)` copies them and
  refuses symlinks. A story without a file is `CopyError::NoStoryFile`.
- `brief::for_story` builds brief format 2 (design and plan paths for the run's role).

## Add a rule

1. Add a variant to `Rule`, its entry in `Rule::ALL` and its name in `Rule::name`
   (`src/finding.rs`).
2. Write one module in `src/check/` with `pub(crate) fn check(cx: &Context<'_>) -> Vec<Finding>`.
3. Declare the module in `src/check/mod.rs` and add one line, `<module>::check,`, to `RULES`.
4. Add `tests/fixtures/invalid/<rule>-<case>` and a test.

## Schemas

The schemas are generated from the models with `schemars` and committed in `schemas/`
(`<name>.schema.json`). After changing a model, regenerate them:

```sh
cargo run -p loom -- plan schemas crates/loom-plan/schemas
```

The test `committed_schemas_equal_generated_ones` fails when the committed files drift from the
models.

## Fixtures

In `tests/fixtures/`:

- `valid/`: a synthetic planning repo that reads and checks without errors.
- `invalid/<rule>-<case>/`: one small repo per finding; the tests expect that rule.
- `cases/`: repos for readiness, `after` names and other behaviour cases.
- `po-templates/`: the BMad PO templates, which must validate against the schemas.
- `models/`: single files for the model tests.

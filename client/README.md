# Athena language server for VS Code

Editor support for the [Athena](https://proofcentral.org/athena/) proof language.

## Features

- **Go to definition** (`F12`, Vim `gd`) for everything defined in `.ath` files: `define`,
  `declare`, `assert`, `conclude`, `datatype` and `structure` (sorts, constructors, selectors),
  `module`, `primitive-method`, `overload`, and local names (`pick-any`, `assume`, `let`,
  `pick-witness`, quantified variables, pattern variables, named proof steps). Names are resolved
  as Athena does: module by module from the innermost, the definition or `open` made last before
  the use wins, following the order of the `load`s (next to the file, then
  `$ATHENA_HOME/lib/basic` and `lib/main`). On a `load "..."` string, go to definition opens the
  file.
- **Find references** (`Shift+F12`), **highlight** of the occurrences under the cursor, and
  **rename** (`F2`), across the workspace.
- **Hover** (Vim `gh`): the defining text, the kind, the file and line, and the comment written
  above the definition (`## @why ... @how ...` tags are shown as labels). On a hypothesis it shows
  what it stands for, e.g. `h := (A & B)`.
- **Outline** and breadcrumbs, **workspace symbol search** (`Ctrl+T`).
- **Completion** of local names, global names (qualified as needed), keywords and `load` paths,
  and **signature help** inside `(f ...)` applications.
- **Semantic highlighting**: sorts, constructors, functions, theorems, axioms, hypotheses and
  variables are coloured by what they resolve to.
- **Reference counts** above definitions (`athena.codeLens.references`).
- **Proof context** (**Athena: Show Proof Context**): a panel beside the editor that follows the
  cursor and shows the goals of the enclosing `conclude`, `by-induction` and `datatype-cases`
  (a goal named by a `define` shows its sentence), the current case, and the hypotheses,
  variables, `let` bindings and named steps in scope. It is read from the text: the goals of
  `chain` steps are not computed.
- **Who uses what** (**Show Call Hierarchy**, `Shift+Alt+H`): for a definition, the definitions
  and proofs that use it (incoming) and those it uses (outgoing), as trees.
- **What a theorem rests on**: a lens above each proved sentence (`athena.codeLens.trust`) and a
  line in its hover, following the uses down to the asserts: the assumptions listed in
  `athena.trust.assumptionsFile` (by label, A1, A2, ...), datatype axioms, other asserts, and any
  `force` or external prover (`vprove-from`, ...). Clicking the lens lists them. The walk stops at
  definitions of the Athena library, whose methods are the trusted base. It follows names, so an
  assert a proof uses without naming it (through the assumption base) is not seen.
- **Athena: List Unused Definitions**: the definitions that no other definition uses, by file.
  Proving a sentence does not count as using it. Those named in the contract are marked.
- **Counterparts** (**Athena: Go to Counterpart**, and a line in the hover): the MOSH, Maude and
  Elixir names of an Athena definition, from the tables of `athena.contract.file`, opened at their
  declaration (`op`, `lemma`, `defmodule`/`def`).
- Syntax errors and unresolved `load`s as diagnostics; folding; smart selection
  (`Shift+Alt+Right`).
- **Athena: Check Current File with Athena** runs Athena on the file (load, completion marker,
  quit) and shows its errors in the Problems panel. Athena re-checks every proof, which can take
  long: it runs only when asked.

Files ignored by git (for example `vm-runs/` or `_build/`) are not indexed. More can be excluded
with `athena.index.exclude`.

## Settings

| Setting | Meaning |
| --- | --- |
| `athena.home` | The Athena installation (`ATHENA_HOME`). Needed if VS Code does not see the environment variable. |
| `athena.index.exclude` | Extra glob patterns of files not to index. |
| `athena.codeLens.references` | Reference counts above definitions. |
| `athena.codeLens.trust` | What each proved sentence rests on, above it. |
| `athena.trust.assumptionsFile` | Optional list of assumptions, relative to the workspace folder (format below). |
| `athena.contract.file` | Optional contract tables, relative to the workspace folder (format below). |
| `athena.contract.skipFolders` | Folders the search for counterparts skips, besides the build folders. |
| `athena.server.path` | Use another server binary. |
| `athena.check.command`, `athena.check.timeout` | How the check command runs Athena. |

## Project documents

Both are optional and off until configured, for instance in the workspace's
`.vscode/settings.json`.

**List of assumptions** (`athena.trust.assumptionsFile`): a markdown file. In every `## ` section
whose heading mentions assumptions (and not "not assumptions"), each backticked name, and the first
word of each indented code line, that is the qualified name of an `assert` marks that assert as an
assumption. Its label is the nearest bold `**A1.**`, `**A2.**`, ... above it. The trust lens then
names the labels instead of only counting asserts.

```markdown
## Assumptions that are not definitions

**A1. Extensionality.** `Set.set-identity` says which sets are equal.

**A2. Clauses on structures.**

    Set.in-def      ...
    Set.union-def   ...
```

**Contract** (`athena.contract.file`): markdown tables whose header row names some of the forms
`MOSH`, `Maude`, `Athena` and `Elixir` (one must be `Athena`). Each cell holds backticked names.
A row links the Athena names of its `Athena` cell to the names of the other cells; when two cells
hold the same number of names, the k-th goes with the k-th. Counterparts are found by searching the
workspace: `op`, `ops`, `sort` and `lemma` declarations in `.mosh` and `.maude` files, and
`defmodule` with `def` in `.ex` files (`Module.fun/arity`).

```markdown
| MOSH | Maude | Athena | Elixir |
| --- | --- | --- | --- |
| `s < t` | `_<_` | `TOK.<` | `Token.lt?/2` |
```

## Vim (VSCodeVim)

`gd` (definition) and `gh` (hover) work out of the box. Useful additions to `settings.json`:

```json
"vim.normalModeKeyBindingsNonRecursive": [
    { "before": ["g", "r"], "commands": ["editor.action.goToReferences"] },
    { "before": ["g", "R"], "commands": ["editor.action.rename"] },
    { "before": ["g", "s"], "commands": ["workbench.action.gotoSymbol"] },
    { "before": ["g", "S"], "commands": ["workbench.action.showAllSymbols"] },
    { "before": ["g", "p"], "commands": ["editor.action.peekDefinition"] }
]
```

Other commands worth a key: `references-view.showCallHierarchy` (who uses / what it uses),
`athena.showProofContext`, `athena.showTrust`, `athena.goToCounterpart`.

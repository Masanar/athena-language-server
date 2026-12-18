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
| `athena.server.path` | Use another server binary. |
| `athena.check.command`, `athena.check.timeout` | How the check command runs Athena. |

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


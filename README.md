> The changes of December 2026 in this fork (parser fixes, the `analysis` crate, the rewritten language server and VS Code client, and the tools around them) were made by Claude (Anthropic), through Claude Code, at the request of the fork's owner.

# Athena Language Server

A language server implementation for the Athena proof language.

## Installing in VS Code

You need `cargo`, `npm` and the `code` command on `PATH`. One command builds the server in
release mode, bundles it into the extension, packages the `.vsix` and installs it:

```bash
cargo xtask install
```

The same by hand (for instance to build on another machine and install the `.vsix` here):

```bash
cargo build --release -p athena-language-server
mkdir -p client/server && cp target/release/athena-language-server client/server/
cd client && npm install && npx vsce package --no-dependencies -o athena-language-server.vsix
code --install-extension athena-language-server.vsix --force
```

Then run **Developer: Reload Window** in VS Code and open a folder with `.ath` files. If VS Code
does not see `ATHENA_HOME`, set `athena.home` in the settings, otherwise `load "nat-less"` and the
other library loads are not resolved. Uninstall the older `athenafoundation.athena-language`
extension if it is installed: it registers the same language and commands. To update, run the
same steps again.

## Features

Go to definition, find references, rename, document highlights, hover (definition text, place,
doc comment, and the sentence behind a hypothesis), outline and workspace symbols, completion
(names and `load` paths), signature help, semantic highlighting, reference counts, folding,
selection ranges, syntax diagnostics, and a command that runs Athena on the current file and
reports its errors. See [client/README.md](client/README.md) for the details and the settings.

Names are resolved the way Athena resolves them: local binders first (parameters, `pick-any`,
`assume`, `let`, patterns, quantifiers, named steps), then the enclosing modules, the opened
modules, and the files reached through `load`, including the Athena library under
`ATHENA_HOME` and the files Athena loads at start up.

## Implementation

- `crates/parser`, `crates/syntax`: the lossless parser. It parses every file of the Athena 1.6.1
  library except a few old prefix forms in unit-test files.
- `crates/analysis`: the workspace index and all editor features, computed on the syntax tree.
- `crates/athena-language-server`: the LSP server (`lsp-server`), one thread per request.
- `client`: the VS Code extension. It bundles the server binary.

The crates `base-db`, `hir`, `ide-db` and `ide` hold an earlier, incomplete semantic layer that
the server no longer uses.

// Integration test run inside a real VS Code (see run.sh), on the test project in fixture/. It
// opens token.ath, waits for the server, and checks each feature through VS Code's own commands,
// including `gd` typed through VSCodeVim when that extension is present. Checks that need the
// Athena library or the athena executable are skipped without them. Results go to
// $ATHENA_TEST_OUT.
const vscode = require("vscode");
const fs = require("fs");
const path = require("path");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

exports.run = async function () {
    const out = process.env.ATHENA_TEST_OUT;
    const results = [];
    const record = (name, ok, info) => results.push({ name, ok: !!ok, info: info === undefined ? "" : String(info).slice(0, 300) });
    try {
        const root = vscode.workspace.workspaceFolders[0].uri.fsPath;
        const rel = process.env.ATHENA_TEST_FILE || "token.ath";
        const uri = vscode.Uri.file(path.join(root, rel));
        const doc = await vscode.workspace.openTextDocument(uri);
        const editor = await vscode.window.showTextDocument(doc);
        const ext = vscode.extensions.getExtension("athena-foundation.athena-language-support-vscode");
        record("extension found", ext);
        await ext.activate();
        record("extension active", ext.isActive);
        const text = doc.getText();
        const pos = (needle, delta) => doc.positionAt(text.indexOf(needle) + delta);
        const until = async (f, tries = 60) => {
            for (let i = 0; i < tries; i++) {
                try {
                    const r = await f();
                    if (r) return r;
                } catch (e) { /* server still starting */ }
                await sleep(500);
            }
            return null;
        };
        const fileOf = (loc) => path.basename((loc.targetUri || loc.uri).fsPath);

        const defs = await until(async () => {
            const r = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", uri, pos("[token-datatype]", 1));
            return r && r.length ? r : null;
        });
        record("definition in file", defs && fileOf(defs[0]) === "token.ath", defs && fileOf(defs[0]));

        const home = process.env.ATHENA_HOME;
        if (home && fs.existsSync(path.join(home, "lib", "basic"))) {
            const lib = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", uri, pos("m N.< n", 2));
            record("definition in Athena library (ATHENA_HOME)", lib && lib.length && fileOf(lib[0]) === "nat-less.ath", lib && lib.length && fileOf(lib[0]));
        } else {
            record("definition in Athena library (skipped: no ATHENA_HOME)", true);
        }

        const hovers = await vscode.commands.executeCommand("vscode.executeHoverProvider", uri, pos("[h ==>", 1));
        const hoverText = (hovers || []).map((h) => h.contents.map((c) => c.value || c).join("\n")).join("\n");
        record("hover on hypothesis", hoverText.includes("h := ((tok m) = (tok n))"), hoverText);

        const refs = await vscode.commands.executeCommand("vscode.executeReferenceProvider", uri, pos("declare <:", 8));
        record("references", refs && refs.length >= 5, refs && refs.length);

        const syms = await vscode.commands.executeCommand("vscode.executeDocumentSymbolProvider", uri);
        record("outline", syms && syms.length > 0, syms && syms.map((s) => s.name).join(","));

        const ws = await vscode.commands.executeCommand("vscode.executeWorkspaceSymbolProvider", "irreflexive");
        record("workspace symbols", ws && ws.length > 0, ws && ws.length);

        const comp = await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", uri, pos("[token-datatype]", 5));
        const labels = comp ? comp.items.map((i) => (typeof i.label === "string" ? i.label : i.label.label)) : [];
        record("completion", labels.includes("token-datatype"), labels.slice(0, 8).join(","));

        const tokens = await vscode.commands.executeCommand("vscode.provideDocumentSemanticTokens", uri);
        record("semantic tokens", tokens && tokens.data && tokens.data.length > 50, tokens && tokens.data && tokens.data.length / 5);

        const lenses = await vscode.commands.executeCommand("vscode.executeCodeLensProvider", uri, 10);
        const titles = (lenses || []).filter((l) => l.command).map((l) => l.command.title);
        record("reference-count lenses", titles.some((t) => /reference/.test(t)), titles.slice(0, 3).join(" | "));

        const folds = await vscode.commands.executeCommand("vscode.executeFoldingRangeProvider", uri);
        record("folding", folds && folds.length > 0, folds && folds.length);

        const useUri = vscode.Uri.file(path.join(root, "use.ath"));
        await vscode.workspace.openTextDocument(useUri);
        const links = await until(async () => {
            const r = await vscode.commands.executeCommand("vscode.executeLinkProvider", useUri);
            return r && r.length ? r : null;
        }, 20);
        record("load links", links && links.length > 0, links && links.map((l) => l.target && path.basename(l.target.fsPath)).join(","));

        const edit = await vscode.commands.executeCommand("vscode.executeDocumentRenameProvider", uri, pos("[token-datatype]", 1), "pid-dt");
        record("rename (computed, not applied)", edit && edit.size > 0, edit && edit.size);

        // Vim: put the cursor on a use of `token-datatype` and type `gd`. VSCodeVim attaches to
        // an editor some time after it activates, so the keys are retried a few times.
        const vim = vscode.extensions.getExtension("vscodevim.vim");
        if (vim) {
            await vim.activate();
            const use = pos("[token-datatype]", 3);
            let moved = null;
            for (let attempt = 0; attempt < 6 && !moved; attempt++) {
                await sleep(1000);
                const editor = await vscode.window.showTextDocument(doc);
                editor.selection = new vscode.Selection(use, use);
                await vscode.commands.executeCommand("type", { text: "\u001b" });
                await vscode.commands.executeCommand("type", { text: "g" });
                await vscode.commands.executeCommand("type", { text: "d" });
                moved = await until(async () => {
                    const e = vscode.window.activeTextEditor;
                    const line = e && e.selection.active.line;
                    return line !== undefined && line !== use.line ? e : null;
                }, 6);
            }
            const now = vscode.window.activeTextEditor;
            const at = moved ? moved.document.lineAt(moved.selection.active.line).text : "";
            if (!moved && !vscode.window.state.focused) {
                // Keys typed through the `type` command reach VSCodeVim only in a focused window.
                record("vim gd (skipped: the test window did not have focus)", true);
            } else {
                record("vim gd", at.includes("token-datatype"),
                    at || `cursor stayed at ${now && path.basename(now.document.uri.fsPath)}:${now && now.selection.active.line + 1}, window focused`);
            }
        } else {
            record("vim gd (VSCodeVim not loaded, skipped)", true);
        }

        // The dependency graph is built in the background after indexing.
        const lensTitles = await until(async () => {
            const ls = await vscode.commands.executeCommand("vscode.executeCodeLensProvider", uri, 50);
            const ts = (ls || []).filter((l) => l.command).map((l) => l.command.title);
            return ts.some((t) => t.startsWith("rests on:")) ? ts : null;
        }, 60);
        record("trust lens", lensTitles, lensTitles && lensTitles.find((t) => t.startsWith("rests on:")));

        const callItems = await vscode.commands.executeCommand("vscode.prepareCallHierarchy", uri, pos("declare <:", 8));
        const incoming = callItems && callItems.length
            ? await vscode.commands.executeCommand("vscode.provideIncomingCalls", callItems[0])
            : [];
        record("call hierarchy: who uses TOK.<", incoming && incoming.length > 2, incoming && incoming.slice(0, 4).map((c) => c.from.name).join(", "));
        const thm = await vscode.commands.executeCommand("vscode.prepareCallHierarchy", uri, pos("conclude transitive", 10));
        const outgoing = thm && thm.length
            ? await vscode.commands.executeCommand("vscode.provideOutgoingCalls", thm[0])
            : [];
        record("call hierarchy: what TOK.transitive uses", outgoing && outgoing.some((c) => c.to.name === "TOK.lt-def"), outgoing && outgoing.map((c) => c.to.name).join(", "));

        const h2 = await vscode.commands.executeCommand("vscode.executeHoverProvider", uri, pos("conclude transitive", 10));
        const h2text = (h2 || []).map((h) => h.contents.map((c) => c.value || c).join("\n")).join("\n");
        record("hover: rests on + counterparts", h2text.includes("Rests on") && h2text.includes("A1") && h2text.includes("Counterparts") && h2text.includes("token.mosh"),
            h2text.split("\n").filter((l) => /Rests on|Counterparts/.test(l)).join(" | "));

        editor.selection = new vscode.Selection(pos("==> (i N.< k)", 4), pos("==> (i N.< k)", 4));
        await vscode.commands.executeCommand("athena.showProofContext");
        await sleep(800);
        const panelOpen = vscode.window.tabGroups.all.some((g) => g.tabs.some((t) => t.label === "Athena Context"));
        record("proof context panel opens", panelOpen);
        await vscode.window.showTextDocument(doc);

        // Athena: Check Current File on a two-line file with an unbound name.
        const athenaExe = home && fs.existsSync(path.join(home, "athena"));
        if (!athenaExe) {
            record("check file with Athena (skipped: no $ATHENA_HOME/athena)", true);
        } else {
        const bad = vscode.Uri.file(path.join(root, "zz_check_test.ath"));
        fs.writeFileSync(bad.fsPath, "declare c: Boolean\ndefine x := (foo c)\n");
        await vscode.window.showTextDocument(await vscode.workspace.openTextDocument(bad));
        await vscode.commands.executeCommand("athena.checkFile");
        const diags = vscode.languages.getDiagnostics(bad).filter((d) => d.source === "athena");
        record("check file with Athena", diags.length === 1 && diags[0].range.start.line === 1 && /Unbound identifier: foo/.test(diags[0].message),
            diags.map((d) => `${d.range.start.line + 1}:${d.range.start.character + 1} ${d.message}`).join(" | "));
        fs.unlinkSync(bad.fsPath);
        await vscode.window.showTextDocument(doc);
        }

        await vscode.commands.executeCommand("athena.restartServer");
        const again = await until(async () => {
            const r = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", uri, pos("[token-datatype]", 1));
            return r && r.length ? r : null;
        });
        record("restart server", again);
    } catch (e) {
        record("exception", false, e && e.stack);
    }
    fs.writeFileSync(out, JSON.stringify(results, null, 2));
    if (results.some((r) => !r.ok)) {
        throw new Error("some checks failed");
    }
};

import * as cp from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

/** The language id, shared with AthenaFoundation/vscode-athena. */
const LANGUAGE = "ath";
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
} from "vscode-languageclient/node";

let client: LanguageClient | undefined;
let output: vscode.OutputChannel;
let checkOutput: vscode.OutputChannel;
let checkDiagnostics: vscode.DiagnosticCollection;

function expandHome(p: string): string {
    return p.startsWith("~/") ? path.join(os.homedir(), p.slice(2)) : p;
}

function config() {
    return vscode.workspace.getConfiguration("athena");
}

/** The server binary: the setting, then the copy bundled in the extension, then PATH. */
function serverCommand(ctx: vscode.ExtensionContext): string {
    const configured = config().get<string>("server.path");
    if (configured && configured.trim() !== "") {
        return expandHome(configured.trim());
    }
    const exe =
        process.platform === "win32"
            ? "athena-language-server.exe"
            : "athena-language-server";
    const bundled = ctx.asAbsolutePath(path.join("server", exe));
    if (fs.existsSync(bundled)) {
        try {
            fs.accessSync(bundled, fs.constants.X_OK);
        } catch {
            // Some ways of unpacking an extension drop the executable bit.
            try {
                fs.chmodSync(bundled, 0o755);
            } catch (e) {
                output.appendLine(`cannot make ${bundled} executable: ${e}`);
            }
        }
        return bundled;
    }
    return "athena-language-server";
}

async function startClient(ctx: vscode.ExtensionContext) {
    const cfg = config();
    const run = {
        command: serverCommand(ctx),
        options: { env: { ...process.env, RUST_BACKTRACE: "1" } },
    };
    const serverOptions: ServerOptions = { run, debug: run };
    const home = cfg.get<string>("home");
    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: "file", language: LANGUAGE }],
        synchronize: {
            fileEvents: [
                vscode.workspace.createFileSystemWatcher("**/*.ath"),
                vscode.workspace.createFileSystemWatcher("**/*.md"),
            ],
        },
        initializationOptions: {
            athenaHome: home && home.trim() !== "" ? expandHome(home.trim()) : null,
            exclude: cfg.get<string[]>("index.exclude") ?? [],
            codeLens: cfg.get<boolean>("codeLens.references", true),
            trustLens: cfg.get<boolean>("codeLens.trust", true),
            assumptionsFile: cfg.get<string>("trust.assumptionsFile") || null,
            contractFile: cfg.get<string>("contract.file") || null,
            contractSkipFolders: cfg.get<string[]>("contract.skipFolders") ?? [],
        },
        outputChannel: output,
    };
    client = new LanguageClient(
        "athena-language-server",
        "Athena Language Server",
        serverOptions,
        clientOptions
    );
    await client.start();
}

async function restartClient(ctx: vscode.ExtensionContext) {
    if (client) {
        const c = client;
        client = undefined;
        try {
            await c.stop();
        } catch (e) {
            output.appendLine(`stopping the server failed: ${e}`);
        }
    }
    await startClient(ctx);
}

/** Used by the reference-count lenses: the server sends LSP values, VS Code wants its own. */
async function showReferences(uri: string, position: any, locations: any[]) {
    if (!client) {
        return;
    }
    const conv = client.protocol2CodeConverter;
    await vscode.commands.executeCommand(
        "editor.action.showReferences",
        vscode.Uri.parse(uri),
        conv.asPosition(position),
        locations.map((l) => conv.asLocation(l))
    );
}

async function showSyntaxTree() {
    const editor = vscode.window.activeTextEditor;
    if (!client || !editor || editor.document.languageId !== LANGUAGE) {
        return;
    }
    const tree: string = await client.sendRequest("athena/syntaxTree", {
        uri: editor.document.uri.toString(),
    });
    const doc = await vscode.workspace.openTextDocument({ content: tree });
    await vscode.window.showTextDocument(doc, vscode.ViewColumn.Beside);
}

function toLocation(l: any): vscode.Location | undefined {
    return client && l ? client.protocol2CodeConverter.asLocation(l) : undefined;
}

async function openLocation(loc: vscode.Location | undefined) {
    if (!loc) {
        return;
    }
    const editor = await vscode.window.showTextDocument(loc.uri);
    editor.selection = new vscode.Selection(loc.range.start, loc.range.start);
    editor.revealRange(loc.range, vscode.TextEditorRevealType.InCenterIfOutsideViewport);
}

function positionParams(editor: vscode.TextEditor, position?: vscode.Position) {
    return {
        textDocument: { uri: editor.document.uri.toString() },
        position: client!.code2ProtocolConverter.asPosition(position ?? editor.selection.active),
    };
}

interface Located extends vscode.QuickPickItem {
    location?: vscode.Location;
}

/** A quick pick of items grouped under separators; picking one opens it. */
async function pickLocation(title: string, groups: [string, Located[]][]) {
    const items: Located[] = [];
    for (const [name, list] of groups) {
        if (list.length === 0) {
            continue;
        }
        items.push({ label: name, kind: vscode.QuickPickItemKind.Separator });
        items.push(...list);
    }
    const picked = await vscode.window.showQuickPick(items, {
        title,
        matchOnDescription: true,
        matchOnDetail: true,
    });
    await openLocation(picked?.location);
}

/** What a theorem rests on (from its trust lens, or at the cursor). */
async function showTrust(uri?: string, position?: any) {
    const editor = vscode.window.activeTextEditor;
    if (!client || !editor) {
        return;
    }
    const params = uri
        ? { textDocument: { uri }, position }
        : positionParams(editor);
    const r: any = await client.sendRequest("athena/trust", params);
    if (!r) {
        vscode.window.showInformationMessage("Put the cursor on a theorem.");
        return;
    }
    const groups = new Map<string, Located[]>();
    for (const it of r.items) {
        const list = groups.get(it.group) ?? [];
        list.push({ label: it.name, detail: it.detail, location: toLocation(it.location) });
        groups.set(it.group, list);
    }
    const order = [...groups.keys()].sort((a, b) => {
        const rank = (g: string) =>
            g.startsWith("assumption") ? 0 : g === "force" ? 1 : g === "external prover" ? 2 : g === "other assert" ? 3 : 4;
        return rank(a) - rank(b) || a.localeCompare(b, undefined, { numeric: true });
    });
    await pickLocation(
        `${r.name} rests on ${r.summary} (${r.reached} definitions reached)`,
        order.map((g) => [g, groups.get(g)!])
    );
}

async function listUnused() {
    if (!client) {
        return;
    }
    const items: any[] = await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Window, title: "Athena: finding unused definitions" },
        () => client!.sendRequest("athena/unused", {})
    );
    const byFile = new Map<string, Located[]>();
    for (const it of items) {
        const list = byFile.get(it.file) ?? [];
        list.push({
            label: it.name,
            description: `${it.kind}${it.exported ? " · in the contract" : ""}`,
            detail: `${it.file}:${it.line}`,
            location: toLocation(it.location),
        });
        byFile.set(it.file, list);
    }
    const files = [...byFile.keys()].sort();
    await pickLocation(
        `${items.length} definitions that no other definition uses (proofs of a sentence do not count)`,
        files.map((f) => [f, byFile.get(f)!])
    );
}

async function goToCounterpart() {
    const editor = vscode.window.activeTextEditor;
    if (!client || !editor || editor.document.languageId !== LANGUAGE) {
        return;
    }
    const r: any = await client.sendRequest("athena/counterparts", positionParams(editor));
    if (!r) {
        vscode.window.showInformationMessage("Put the cursor on an Athena definition.");
        return;
    }
    const found: Located[] = r.items.map((it: any) => ({
        label: `${it.form}: ${it.name}`,
        description: it.location ? vscode.workspace.asRelativePath(vscode.Uri.parse(it.location.uri)) : "not found in the sources",
        location: toLocation(it.location),
    }));
    if (found.length === 0) {
        vscode.window.showInformationMessage(`${r.name} has no row in the contract.`);
        return;
    }
    const located = found.filter((f) => f.location);
    if (located.length === 1 && !r.contract) {
        await openLocation(located[0].location);
        return;
    }
    const rows: Located[] = r.contract
        ? [{ label: "the row of the contract", location: toLocation(r.contract) }]
        : [];
    await pickLocation(`Counterparts of ${r.name}`, [
        ["counterparts", found],
        ["contract", rows],
    ]);
}

function escapeHtml(s: string): string {
    return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** The proof context beside the editor, following the cursor. */
class ContextPanel {
    private panel: vscode.WebviewPanel | undefined;
    private timer: NodeJS.Timeout | undefined;
    private locations: (vscode.Location | undefined)[] = [];

    show() {
        if (this.panel) {
            this.panel.reveal(vscode.ViewColumn.Beside, true);
        } else {
            this.panel = vscode.window.createWebviewPanel(
                "athenaContext",
                "Athena Context",
                { viewColumn: vscode.ViewColumn.Beside, preserveFocus: true },
                { enableScripts: true, retainContextWhenHidden: true }
            );
            this.panel.onDidDispose(() => (this.panel = undefined));
            this.panel.webview.onDidReceiveMessage((m) => {
                if (typeof m?.open === "number") {
                    void openLocation(this.locations[m.open]);
                }
            });
        }
        void this.update();
    }

    schedule() {
        if (!this.panel) {
            return;
        }
        if (this.timer) {
            clearTimeout(this.timer);
        }
        this.timer = setTimeout(() => void this.update(), 120);
    }

    private async update() {
        const editor = vscode.window.activeTextEditor;
        if (!this.panel || !client || !editor || editor.document.languageId !== LANGUAGE) {
            return;
        }
        let r: any;
        try {
            r = await client.sendRequest("athena/proofContext", positionParams(editor));
        } catch {
            return;
        }
        if (!this.panel) {
            return;
        }
        this.locations = [];
        const items: any[] = r?.items ?? [];
        const section = (title: string, kinds: string[]) => {
            const rows = items
                .map((it, i) => ({ it, i }))
                .filter(({ it }) => kinds.includes(it.kind));
            if (rows.length === 0) {
                return "";
            }
            const body = rows
                .map(({ it }, k) => {
                    const idx = this.locations.length;
                    this.locations.push(toLocation(it.location));
                    const last = kinds.includes("goal") && k === rows.length - 1 ? " current" : "";
                    const name = it.name ? `<b>${escapeHtml(it.name)}</b> ` : "";
                    return `<div class="entry${last}"><a data-i="${idx}">${escapeHtml(it.via)}</a> ${name}<pre>${escapeHtml(it.text)}</pre></div>`;
                })
                .join("");
            return `<h3>${title}</h3>${body}`;
        };
        const html =
            items.length === 0
                ? `<p class="empty">No proof context here. Put the cursor inside a proof.</p>`
                : section("Goals", ["goal", "case"]) +
                  section("Hypotheses", ["hypothesis"]) +
                  section("Variables", ["variable"]) +
                  section("Bindings and named steps", ["binding", "step"]);
        const nonce = Math.random().toString(36).slice(2);
        this.panel.webview.html = `<!DOCTYPE html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}';">
<style>
body { font-family: var(--vscode-font-family); font-size: var(--vscode-font-size); color: var(--vscode-foreground); padding: 0 8px; }
h3 { font-size: 0.85em; text-transform: uppercase; letter-spacing: 0.05em; color: var(--vscode-descriptionForeground); margin: 14px 0 4px; }
.entry { border-left: 2px solid var(--vscode-editorWidget-border, #555); padding: 2px 0 2px 8px; margin: 4px 0; }
.entry.current { border-left-color: var(--vscode-focusBorder); }
a { color: var(--vscode-textLink-foreground); cursor: pointer; font-size: 0.9em; }
pre { font-family: var(--vscode-editor-font-family); font-size: var(--vscode-editor-font-size); white-space: pre-wrap; margin: 2px 0 0; }
.empty, .note { color: var(--vscode-descriptionForeground); }
</style></head><body>
<p class="note">${escapeHtml(r?.file ?? "")} · read from the text, nothing is evaluated</p>
${html}
<script nonce="${nonce}">
const vscode = acquireVsCodeApi();
document.querySelectorAll("a[data-i]").forEach(a => a.addEventListener("click", () => vscode.postMessage({ open: Number(a.dataset.i) })));
</script></body></html>`;
    }
}

const ERROR_LINE = /^(.+?\.ath):(\d+):(\d+): (.*)$/;

/**
 * Runs Athena on the active file, as `athena/check.sh` does: load the file, print a completion
 * marker, quit. Athena always exits with 0, so the verdict comes from the output.
 */
async function checkFile() {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== LANGUAGE) {
        vscode.window.showWarningMessage("Open an Athena file to check it.");
        return;
    }
    if (editor.document.isDirty) {
        await editor.document.save();
    }
    const file = editor.document.uri.fsPath;
    const cfg = config();
    const env = { ...process.env };
    const home = cfg.get<string>("home");
    if (home && home.trim() !== "") {
        env.ATHENA_HOME = expandHome(home.trim());
    }
    let command = cfg.get<string>("check.command") || "athena";
    if (command === "athena" && env.ATHENA_HOME) {
        const inHome = path.join(env.ATHENA_HOME, "athena");
        if (fs.existsSync(inHome)) {
            command = inHome;
        }
    }
    const timeout = Math.max(1, cfg.get<number>("check.timeout", 300)) * 1000;
    const quoted = file.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
    const input = `(load "${quoted}")\n(print "\\nCHECK-COMPLETE\\n")\nquit\n`;

    checkOutput.clear();
    checkOutput.appendLine(`Checking ${file}`);
    checkOutput.appendLine(`with ${command} (timeout ${timeout / 1000} s)`);
    checkDiagnostics.clear();

    await vscode.window.withProgress(
        {
            location: vscode.ProgressLocation.Notification,
            title: `Athena: checking ${path.basename(file)}`,
            cancellable: true,
        },
        (_progress, token) =>
            new Promise<void>((resolve) => {
                const started = Date.now();
                let out = "";
                let killed = "";
                const proc = cp.spawn(command, [], { cwd: path.dirname(file), env });
                const timer = setTimeout(() => {
                    killed = "timed out";
                    proc.kill();
                }, timeout);
                token.onCancellationRequested(() => {
                    killed = "cancelled";
                    proc.kill();
                });
                proc.stdout.on("data", (d) => (out += d.toString()));
                proc.stderr.on("data", (d) => (out += d.toString()));
                proc.on("error", (e) => {
                    clearTimeout(timer);
                    vscode.window.showErrorMessage(
                        `Could not run Athena (${command}): ${e.message}. Set athena.check.command or athena.home.`
                    );
                    resolve();
                });
                proc.on("close", () => {
                    clearTimeout(timer);
                    report(file, out, killed, (Date.now() - started) / 1000);
                    resolve();
                });
                proc.stdin.write(input);
                proc.stdin.end();
            })
    );
}

function report(file: string, out: string, killed: string, seconds: number) {
    const lines = out.split(/\r?\n/);
    const byFile = new Map<string, vscode.Diagnostic[]>();
    const add = (f: string, d: vscode.Diagnostic) => {
        const list = byFile.get(f) ?? [];
        list.push(d);
        byFile.set(f, list);
    };
    let errors = 0;
    for (const raw of lines) {
        const line = raw.replace(/^>\s*/, "");
        const m = ERROR_LINE.exec(line);
        if (m && /error/i.test(m[4])) {
            errors++;
            const l = Math.max(0, parseInt(m[2], 10) - 1);
            const c = Math.max(0, parseInt(m[3], 10) - 1);
            const d = new vscode.Diagnostic(
                new vscode.Range(l, c, l, Number.MAX_SAFE_INTEGER),
                m[4],
                vscode.DiagnosticSeverity.Error
            );
            d.source = "athena";
            add(path.isAbsolute(m[1]) ? m[1] : path.join(path.dirname(file), m[1]), d);
            checkOutput.appendLine(line);
        } else if (/Proof failed|has not been proved/.test(line)) {
            errors++;
            const d = new vscode.Diagnostic(
                new vscode.Range(0, 0, 0, 0),
                line.trim(),
                vscode.DiagnosticSeverity.Error
            );
            d.source = "athena";
            add(file, d);
            checkOutput.appendLine(line);
        }
    }
    for (const [f, ds] of byFile) {
        checkDiagnostics.set(vscode.Uri.file(f), ds);
    }
    const theorems = lines.filter((l) => l.startsWith("Theorem:")).length;
    const complete = out.includes("CHECK-COMPLETE");
    let verdict: string;
    if (killed) {
        verdict = `Athena ${killed} after ${seconds.toFixed(0)} s: the file is not checked.`;
    } else if (!complete) {
        verdict = `Athena stopped without the completion marker after ${seconds.toFixed(0)} s (heap limit or crash?): the file is not checked.`;
    } else if (errors > 0) {
        verdict = `Athena: ${errors} error(s). The first error aborts the load, so what follows it is unchecked.`;
    } else {
        verdict = `Athena: checked in ${seconds.toFixed(1)} s, no errors, ${theorems} theorem(s).`;
    }
    checkOutput.appendLine(verdict);
    checkOutput.appendLine("(The full Athena output is not shown; errors are in the Problems panel.)");
    if (errors > 0 || killed || !complete) {
        checkOutput.show(true);
        vscode.window.showErrorMessage(verdict);
    } else {
        vscode.window.showInformationMessage(verdict);
    }
}

export async function activate(ctx: vscode.ExtensionContext) {
    output = vscode.window.createOutputChannel("Athena Language Server");
    checkOutput = vscode.window.createOutputChannel("Athena Check");
    checkDiagnostics = vscode.languages.createDiagnosticCollection("athena-check");
    ctx.subscriptions.push(output, checkOutput, checkDiagnostics);

    const contextPanel = new ContextPanel();
    ctx.subscriptions.push(
        vscode.commands.registerCommand("athena.showTrust", showTrust),
        vscode.commands.registerCommand("athena.listUnused", listUnused),
        vscode.commands.registerCommand("athena.goToCounterpart", goToCounterpart),
        vscode.commands.registerCommand("athena.showProofContext", () => contextPanel.show()),
        vscode.window.onDidChangeTextEditorSelection(() => contextPanel.schedule()),
        vscode.window.onDidChangeActiveTextEditor(() => contextPanel.schedule()),
        vscode.commands.registerCommand("athena.restartServer", () => restartClient(ctx)),
        vscode.commands.registerCommand("athena.showReferences", showReferences),
        vscode.commands.registerCommand("athena.checkFile", checkFile),
        vscode.commands.registerCommand("athena-language-server.syntaxTree", showSyntaxTree),
        // Results of a check describe the text that was checked; an edit makes them stale.
        vscode.workspace.onDidChangeTextDocument((e) => {
            if (e.contentChanges.length > 0 && checkDiagnostics.has(e.document.uri)) {
                checkDiagnostics.delete(e.document.uri);
            }
        }),
        vscode.workspace.onDidChangeConfiguration((e) => {
            const affectsServer = [
                "athena.home",
                "athena.server.path",
                "athena.index.exclude",
                "athena.codeLens.references",
                "athena.codeLens.trust",
                "athena.trust.assumptionsFile",
                "athena.contract.file",
                "athena.contract.skipFolders",
            ].some(
                (s) => e.affectsConfiguration(s)
            );
            if (affectsServer) {
                void restartClient(ctx);
            }
        })
    );
    try {
        await startClient(ctx);
    } catch (e) {
        vscode.window.showErrorMessage(
            `The Athena language server did not start: ${e}. Set athena.server.path if the binary is elsewhere.`
        );
    }
}

export async function deactivate(): Promise<void> {
    if (client) {
        await client.stop();
    }
}

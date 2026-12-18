import * as cp from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";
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
        documentSelector: [{ scheme: "file", language: "athena" }],
        synchronize: {
            fileEvents: vscode.workspace.createFileSystemWatcher("**/*.ath"),
        },
        initializationOptions: {
            athenaHome: home && home.trim() !== "" ? expandHome(home.trim()) : null,
            exclude: cfg.get<string[]>("index.exclude") ?? [],
            codeLens: cfg.get<boolean>("codeLens.references", true),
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
    if (!client || !editor || editor.document.languageId !== "athena") {
        return;
    }
    const tree: string = await client.sendRequest("athena/syntaxTree", {
        uri: editor.document.uri.toString(),
    });
    const doc = await vscode.workspace.openTextDocument({ content: tree });
    await vscode.window.showTextDocument(doc, vscode.ViewColumn.Beside);
}

const ERROR_LINE = /^(.+?\.ath):(\d+):(\d+): (.*)$/;

/**
 * Runs Athena on the active file, as `athena/check.sh` does: load the file, print a completion
 * marker, quit. Athena always exits with 0, so the verdict comes from the output.
 */
async function checkFile() {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== "athena") {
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

    ctx.subscriptions.push(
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

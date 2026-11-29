import * as fs from 'node:fs';
import * as path from 'node:path';

import * as vscode from 'vscode';
import {
  LanguageClient,
  type LanguageClientOptions,
  type ServerOptions,
  TransportKind,
} from 'vscode-languageclient/node';

/// The client id also names the trace setting: `seal.trace.server`.
const CLIENT_ID = 'seal';
const CHANNEL_NAME = 'Seal Language Server';

let client: LanguageClient | undefined;
let output: vscode.OutputChannel | undefined;
let traceOutput: vscode.OutputChannel | undefined;

export function activate(context: vscode.ExtensionContext): void {
  output = vscode.window.createOutputChannel(CHANNEL_NAME);
  traceOutput = vscode.window.createOutputChannel(`${CHANNEL_NAME} Trace`);
  context.subscriptions.push(output, traceOutput);

  context.subscriptions.push(
    vscode.commands.registerCommand('seal.restartServer', async () => {
      await restarted(context);
    }),
    vscode.commands.registerCommand('seal.showStatus', async () => {
      await showStatus();
    }),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration('seal.server.path')) {
        await restarted(context);
      }
    }),
  );

  void start(context);
}

export async function deactivate(): Promise<void> {
  const running = client;
  client = undefined;
  await running?.stop();
}

async function restarted(context: vscode.ExtensionContext): Promise<void> {
  await deactivate();
  await start(context);
}

async function start(context: vscode.ExtensionContext): Promise<void> {
  const command = resolveServer(context);
  output?.appendLine(`starting the language server: ${command}`);
  const serverOptions: ServerOptions = {
    run: { command, args: ['--stdio'], transport: TransportKind.stdio },
    debug: {
      command,
      args: ['--stdio', '--log-level', 'debug'],
      transport: TransportKind.stdio,
      options: { cwd: context.extensionUri.fsPath },
    },
  };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ scheme: 'file', language: 'seal' }],
    outputChannel: output,
    traceOutputChannel: traceOutput,
    initializationOptions: configurationOptions(),
    synchronize: { configurationSection: ['seal.diagnostics', 'seal.check'] },
  };
  const next = new LanguageClient(
    CLIENT_ID,
    'Seal Language Server',
    serverOptions,
    clientOptions,
  );
  client = next;
  try {
    await next.start();
  } catch (error) {
    if (client === next) {
      client = undefined;
    }
    const message = error instanceof Error ? error.message : String(error);
    output?.appendLine(`failed to start: ${message}`);
    output?.show(true);
    void vscode.window.showErrorMessage(
      'The Seal language server failed to start. Build it with ' +
        '"cargo build --bin seal-lsp" or set "seal.server.path".',
    );
  }
}

async function showStatus(): Promise<void> {
  if (client === undefined) {
    void vscode.window.showWarningMessage('The Seal language server is not running.');
    return;
  }
  try {
    const status = await client.sendRequest('seal/status', {});
    output?.appendLine(JSON.stringify(status, null, 2));
    output?.show(true);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    void vscode.window.showErrorMessage(`Seal status failed: ${message}`);
  }
}

/// Returns the diagnostics and on-save checker settings sent with `initialize`.
function configurationOptions(): unknown {
  const diagnostics = vscode.workspace.getConfiguration('seal.diagnostics');
  const check = vscode.workspace.getConfiguration('seal.check');
  return {
    seal: {
      diagnostics: {
        enable: diagnostics.get<boolean>('enable', true),
        initialSweep: diagnostics.get<boolean>('initialSweep', true),
        maxPerFile: diagnostics.get<number>('maxPerFile', 500),
      },
      check: {
        onSave: check.get<string>('onSave', 'off'),
        path: check.get<string>('path', ''),
        timeoutSeconds: check.get<number>('timeoutSeconds', 30),
        offline: check.get<boolean>('offline', false),
      },
    },
  };
}

/// Returns the server executable to launch.
///
/// The setting wins, then `SEAL_LSP`, then a development build in the checkout
/// (`target/debug` before `target/release`), and finally the name on `PATH`.
function resolveServer(context: vscode.ExtensionContext): string {
  const configured = vscode.workspace
    .getConfiguration('seal')
    .get<string>('server.path')
    ?.trim();
  if (configured) {
    return configured;
  }
  const fromEnvironment = process.env.SEAL_LSP?.trim();
  if (fromEnvironment) {
    return fromEnvironment;
  }
  const executable = process.platform === 'win32' ? 'seal-lsp.exe' : 'seal-lsp';
  const checkout = path.resolve(context.extensionUri.fsPath, '..', '..');
  const roots = [
    checkout,
    ...(vscode.workspace.workspaceFolders ?? []).map((folder) => folder.uri.fsPath),
  ];
  for (const root of roots) {
    for (const profile of ['debug', 'release']) {
      const candidate = path.join(root, 'target', profile, executable);
      if (fs.existsSync(candidate)) {
        return candidate;
      }
    }
  }
  return executable;
}

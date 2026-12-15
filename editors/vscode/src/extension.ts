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

/// The on-save checker state the server pushes after every run.
interface CheckStatus {
  running: boolean;
  mode: string;
  files: number;
  diagnostics: number;
  lastDurationMs: number;
  lastError: string | null;
}

interface ReloadResult {
  packages: number;
  files: number;
}

/// The target of a hover action link.
interface HoverLocation {
  uri: string;
  line: number;
  character: number;
}

/// The argument of the expansion lens: the address of a generated document.
interface ExpansionTarget {
  uri: string;
}

/// One expansion document, as the server prints it.
interface ExpansionDocument {
  name: string;
  text: string;
}

/// The scheme of the read-only documents the server's expansions are shown in.
const EXPANSION_SCHEME = 'seal-expansion';

let client: LanguageClient | undefined;
let fileWatchers: vscode.FileSystemWatcher[] = [];
let output: vscode.OutputChannel | undefined;
let traceOutput: vscode.OutputChannel | undefined;
let statusItem: vscode.StatusBarItem | undefined;
let statusSubscription: { dispose(): void } | undefined;

import { registerRegionQuotes } from './quotes';

export function activate(context: vscode.ExtensionContext): void {
  output = vscode.window.createOutputChannel(CHANNEL_NAME);
  traceOutput = vscode.window.createOutputChannel(`${CHANNEL_NAME} Trace`);
  context.subscriptions.push(output, traceOutput);

  statusItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 10);
  statusItem.name = 'Seal check';
  statusItem.command = 'seal.showStatus';
  context.subscriptions.push(statusItem);
  renderCheckStatus(undefined);
  statusItem.show();

  context.subscriptions.push(
    vscode.commands.registerCommand('seal.restartServer', async () => {
      await restarted(context);
    }),
    vscode.commands.registerCommand('seal.showStatus', async () => {
      await showStatus();
    }),
    vscode.commands.registerCommand('seal.reloadProject', async () => {
      await reloadProject();
    }),
    vscode.commands.registerCommand('seal.showLocation', async (target: unknown) => {
      await showLocation(target);
    }),
    vscode.commands.registerCommand('seal.showExpansion', async (target: unknown) => {
      await showExpansion(target);
    }),
    vscode.workspace.registerTextDocumentContentProvider(EXPANSION_SCHEME, {
      provideTextDocumentContent: async (uri: vscode.Uri) => {
        return await expansionText(uri);
      },
    }),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration('seal.server.path')) {
        await restarted(context);
      }
    }),
  );

  registerRegionQuotes(context);
  void start(context);
}

export async function deactivate(): Promise<void> {
  statusSubscription?.dispose();
  statusSubscription = undefined;
  for (const watcher of fileWatchers) {
    watcher.dispose();
  }
  fileWatchers = [];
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
  fileWatchers = watchedFiles();
  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: 'file', language: 'seal' },
      // A generated document is read-only, and the server answers its features
      // from the revision that produced its address.
      { scheme: EXPANSION_SCHEME, language: 'seal' },
    ],
    outputChannel: output,
    traceOutputChannel: traceOutput,
    initializationOptions: configurationOptions(),
    synchronize: {
      configurationSection: [
        'seal.diagnostics',
        'seal.check',
        'seal.inlayHints',
        'seal.signatureHelp',
        'seal.completion',
      ],
      fileEvents: fileWatchers,
    },
  };
  const next = new LanguageClient(
    CLIENT_ID,
    'Seal Language Server',
    serverOptions,
    clientOptions,
  );
  client = next;
  statusSubscription?.dispose();
  statusSubscription = next.onNotification(
    'seal/checkStatus',
    (status: CheckStatus) => renderCheckStatus(status),
  );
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

/// Watches the files the server reloads: every Seal source and the manifest.
function watchedFiles(): vscode.FileSystemWatcher[] {
  const watchers: vscode.FileSystemWatcher[] = [];
  for (const folder of vscode.workspace.workspaceFolders ?? []) {
    for (const pattern of ['**/*.sl', '**/seal.toml']) {
      watchers.push(
        vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(folder, pattern)),
      );
    }
  }
  return watchers;
}

async function showLocation(target: unknown): Promise<void> {
  if (target === null || typeof target !== 'object') {
    return;
  }
  const location = target as Partial<HoverLocation>;
  if (
    typeof location.uri !== 'string' ||
    typeof location.line !== 'number' ||
    typeof location.character !== 'number'
  ) {
    return;
  }
  try {
    const document = await vscode.workspace.openTextDocument(
      vscode.Uri.parse(location.uri, true),
    );
    const editor = await vscode.window.showTextDocument(document);
    const position = new vscode.Position(
      Math.max(0, Math.trunc(location.line)),
      Math.max(0, Math.trunc(location.character)),
    );
    editor.selection = new vscode.Selection(position, position);
    editor.revealRange(
      new vscode.Range(position, position),
      vscode.TextEditorRevealType.InCenterIfOutsideViewport,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    void vscode.window.showErrorMessage(`Seal location failed: ${message}`);
  }
}

/// Opens the document a macro call produced.
///
/// The lens carries the address of the document, never its text. The server
/// answers the current revision's text for that address, so an editor that was
/// idle for a while cannot show text the file no longer has.
async function showExpansion(target: unknown): Promise<void> {
  if (target === null || typeof target !== 'object') {
    return;
  }
  const call = target as Partial<ExpansionTarget>;
  if (typeof call.uri !== 'string') {
    return;
  }
  if (client === undefined) {
    void vscode.window.showWarningMessage('The Seal language server is not running.');
    return;
  }
  try {
    const uri = vscode.Uri.parse(call.uri, true);
    if (uri.scheme !== EXPANSION_SCHEME) {
      return;
    }
    const document = await client.sendRequest<ExpansionDocument | null>(
      'seal/expansionDocument',
      { uri: call.uri },
    );
    if (document === null) {
      void vscode.window.showInformationMessage(
        'The macro expansion is no longer at that position. Save the file and try again.',
      );
      return;
    }
    const opened = await vscode.workspace.openTextDocument(uri);
    await vscode.languages.setTextDocumentLanguage(opened, 'seal');
    await vscode.window.showTextDocument(opened, { preview: true });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    void vscode.window.showErrorMessage(`Seal expansion failed: ${message}`);
  }
}

/// Returns the text of one generated document.
///
/// The address names a call, not a file: the server answers the text of the
/// revision it holds, so the provider is the only source of the text and an
/// open document never shows text from an older revision.
async function expansionText(uri: vscode.Uri): Promise<string> {
  if (client === undefined) {
    return '';
  }
  try {
    const document = await client.sendRequest<ExpansionDocument | null>(
      'seal/expansionDocument',
      { uri: uri.toString(true) },
    );
    return document?.text ?? '';
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    output?.appendLine(`expansion ${uri.toString()} failed: ${message}`);
    return '';
  }
}

async function reloadProject(): Promise<void> {
  if (client === undefined) {
    void vscode.window.showWarningMessage('The Seal language server is not running.');
    return;
  }
  try {
    const result = await client.sendRequest<ReloadResult>('seal/reloadProject', {});
    const packages = result.packages === 1 ? 'package' : 'packages';
    const files = result.files === 1 ? 'file' : 'files';
    output?.appendLine(
      `reloaded ${result.packages} ${packages} with ${result.files} ${files}`,
    );
    void vscode.window.showInformationMessage(
      `Seal project reloaded: ${result.packages} ${packages}, ${result.files} ${files}.`,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    void vscode.window.showErrorMessage(`Seal project reload failed: ${message}`);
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

/// Returns the configured on-save mode, shown before the first server update.
function configuredCheckMode(): string {
  return vscode.workspace.getConfiguration('seal.check').get<string>('onSave', 'off');
}

function formatDuration(milliseconds: number): string {
  return milliseconds < 1000 ? `${milliseconds} ms` : `${(milliseconds / 1000).toFixed(1)} s`;
}

/// Renders the on-save checker state in the status bar.
function renderCheckStatus(status: CheckStatus | undefined): void {
  if (statusItem === undefined) {
    return;
  }
  const mode = status?.mode ?? configuredCheckMode();
  statusItem.backgroundColor = undefined;
  if (mode === 'off') {
    statusItem.text = 'Seal: check off';
    statusItem.tooltip =
      'On-save checking is off. Set "seal.check.onSave" to "analysis" or "codegen".';
    return;
  }
  if (status === undefined) {
    statusItem.text = `Seal: ${mode} check`;
    statusItem.tooltip = 'Waiting for the language server to report the on-save checker.';
    return;
  }
  if (status.running) {
    statusItem.text = `$(sync~spin) Seal: ${mode} check`;
    statusItem.tooltip = `Running seal check in ${mode} mode on the saved files.`;
    return;
  }
  const duration = status.lastDurationMs > 0 ? ` in ${formatDuration(status.lastDurationMs)}` : '';
  const details: string[] = [`Seal on-save check (${mode})`];
  if (status.lastError !== null) {
    details.push(`Last error: ${status.lastError}`);
  } else if (status.diagnostics > 0) {
    const noun = status.diagnostics === 1 ? 'diagnostic' : 'diagnostics';
    details.push(`${status.diagnostics} ${noun} in ${status.files} file(s)${duration}.`);
  } else {
    details.push(`The last run reported no diagnostics${duration}.`);
  }
  details.push('Click for the full server status.');
  statusItem.tooltip = details.join('\n');
  if (status.lastError !== null) {
    statusItem.text = `$(warning) Seal: ${mode} check failed`;
    statusItem.backgroundColor = new vscode.ThemeColor('statusBarItem.warningBackground');
    return;
  }
  if (status.diagnostics > 0) {
    const noun = status.diagnostics === 1 ? 'diagnostic' : 'diagnostics';
    statusItem.text = `$(warning) Seal: ${mode}, ${status.diagnostics} ${noun}${duration}`;
    return;
  }
  statusItem.text = `$(check) Seal: ${mode} check${duration}`;
}

/// Returns the diagnostics and on-save checker settings sent with `initialize`.
function configurationOptions(): unknown {
  const diagnostics = vscode.workspace.getConfiguration('seal.diagnostics');
  const check = vscode.workspace.getConfiguration('seal.check');
  const inlayHints = vscode.workspace.getConfiguration('seal.inlayHints');
  const completion = vscode.workspace.getConfiguration('seal.completion');
  const signatureHelp = vscode.workspace.getConfiguration('seal.signatureHelp');
  return {
    seal: {
      hoverActions: true,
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
      inlayHints: {
        enable: inlayHints.get<boolean>('enable', true),
        typeHints: inlayHints.get<boolean>('typeHints', true),
        parameterHints: inlayHints.get<boolean>('parameterHints', true),
        genericHints: inlayHints.get<boolean>('genericHints', true),
        returnTypeHints: inlayHints.get<boolean>('returnTypeHints', true),
      },
      completion: {
        enable: completion.get<boolean>('enable', true),
        autoImport: completion.get<boolean>('autoImport', true),
        snippets: completion.get<boolean>('snippets', true),
        maxItems: completion.get<number>('maxItems', 500),
      },
      signatureHelp: {
        enable: signatureHelp.get<boolean>('enable', true),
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

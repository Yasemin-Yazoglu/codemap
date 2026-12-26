const vscode = require('vscode');
const { execFile } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const LANGUAGES = ['typescript', 'typescriptreact', 'javascript', 'javascriptreact'];

// Runs the installed `codemap` binary without a shell; `input` goes to stdin.
function codemap(root, args, input = '') {
  const installed = path.join(os.homedir(), '.cargo', 'bin', 'codemap');
  const bin = fs.existsSync(installed) ? installed : 'codemap';
  return new Promise((resolve, reject) => {
    const child = execFile(bin, ['--root', root, ...args], (err, stdout, stderr) =>
      err ? reject(new Error(stderr || err.message)) : resolve(stdout));
    child.stdin.end(input);
  });
}

function locate(document) {
  const folder = vscode.workspace.getWorkspaceFolder(document.uri);
  if (!folder || !LANGUAGES.includes(document.languageId)) return;
  const root = folder.uri.fsPath;
  const file = path.relative(root, document.uri.fsPath).split(path.sep).join('/');
  return { root, file };
}

const note = async (target, action, input) =>
  JSON.parse(await codemap(target.root, ['note', action, target.file, target.name], input));

const escapeHtml = (s) => s.replace(/[&<>"]/g, (c) =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function activate(context) {
  // The word whose popup was requested; the hover only answers for it.
  let requested;

  const marker = vscode.window.createTextEditorDecorationType({
    after: { margin: '0 0 0 2em', color: new vscode.ThemeColor('editorWarning.foreground') },
  });

  // Puts a flag behind every function whose explanation is out of date.
  async function mark(editor) {
    const at = editor && locate(editor.document);
    if (!at) return;
    try {
      const notes = JSON.parse(await codemap(at.root, ['note', 'list', at.file]));
      editor.setDecorations(marker, notes.filter((n) => n.stale).map((n) => ({
        range: editor.document.lineAt(n.line - 1).range,
        renderOptions: { after: { contentText: `⚠ ${n.name}: explanation may be outdated` } },
      })));
    } catch (error) {
      vscode.window.setStatusBarMessage(`codemap: ${error.message}`, 5000);
    }
  }

  const markAll = () => vscode.window.visibleTextEditors.forEach(mark);

  async function show() {
    const editor = vscode.window.activeTextEditor;
    const at = editor && locate(editor.document);
    const range = editor && editor.document.getWordRangeAtPosition(editor.selection.start);
    if (!at || !range) return;
    requested = { uri: editor.document.uri.toString(), range };
    await vscode.commands.executeCommand('editor.action.showHover');
  }

  const hover = vscode.languages.registerHoverProvider(LANGUAGES, {
    async provideHover(document, position) {
      const at = locate(document);
      if (!at || !requested || requested.uri !== document.uri.toString()
        || !requested.range.contains(position)) return;
      if (document.isDirty) return new vscode.Hover('Save the file to see its explanation.');
      const target = { ...at, name: document.getText(requested.range) };
      let info;
      try {
        info = await note(target, 'get');
      } catch (error) {
        return new vscode.Hover(new vscode.MarkdownString().appendText(error.message));
      }
      if (!info.found) return;

      // Act on the definition, which may be in another file.
      const definition = { root: at.root, file: info.file, name: info.name };
      const link = (label, command) =>
        `[${label}](command:${command}?${encodeURIComponent(JSON.stringify([definition]))})`;
      const md = new vscode.MarkdownString();
      md.isTrusted = { enabledCommands: ['codemap.edit', 'codemap.delete', 'codemap.approve', 'codemap.why'] };
      md.appendMarkdown(`**${info.name}** — ${info.file}:${info.line}\n\n`);
      if (info.stale) md.appendMarkdown('⚠ **The code changed after this was written.**\n\n');
      // appendText escapes the note, so it can never contain working links.
      if (info.text) md.appendText(info.text);
      else md.appendMarkdown('_No explanation yet._');
      const links = info.text
        ? [info.stale && link('✓ Still correct', 'codemap.approve'), link('Edit', 'codemap.edit'), link('Delete', 'codemap.delete')]
        : [link('Add explanation', 'codemap.edit')];
      links.push(link('Why does it exist?', 'codemap.why'));
      md.appendMarkdown(`\n\n---\n${links.filter(Boolean).join(' · ')}`);
      return new vscode.Hover(md, requested.range);
    },
  });

  async function run(action) {
    try {
      await action();
    } catch (error) {
      vscode.window.showErrorMessage(`codemap: ${error.message}`);
    }
    markAll();
  }

  // A small editor window: VS Code input boxes only allow a single line.
  const edit = (target) => run(async () => {
    const info = await note(target, 'get');
    const panel = vscode.window.createWebviewPanel('codemapNote', `Explain ${target.name}`,
      vscode.ViewColumn.Beside, { enableScripts: true, retainContextWhenHidden: true });
    const nonce = require('crypto').randomBytes(16).toString('hex');
    panel.webview.html = `<!DOCTYPE html><html><head>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'">
<style nonce="${nonce}">
body { font-family: var(--vscode-font-family); padding: 12px; }
textarea { width: 100%; box-sizing: border-box; background: var(--vscode-input-background); color: var(--vscode-input-foreground); }
button { margin-top: 8px; padding: 6px 14px; background: var(--vscode-button-background); color: var(--vscode-button-foreground); border: 0; }
</style></head><body>
<h3>${escapeHtml(target.name)}</h3>
<textarea id="text" rows="10" autofocus placeholder="What does it do, and why does it exist?">${escapeHtml(info.text || '')}</textarea>
<button id="save">Save</button>
<script nonce="${nonce}">
const api = acquireVsCodeApi();
document.getElementById('save').onclick = () => api.postMessage(document.getElementById('text').value);
</script></body></html>`;
    panel.webview.onDidReceiveMessage((text) => run(async () => {
      await note(target, 'set', text); // On failure the panel stays open with the text.
      panel.dispose();
    }));
  });

  const remove = (target) => run(async () => {
    const answer = await vscode.window.showWarningMessage(
      `Delete the explanation of ${target.name}?`, { modal: true }, 'Delete');
    if (answer === 'Delete') await note(target, 'delete');
  });

  const why = (target) => run(async () => {
    const content = await codemap(target.root, ['explain', target.name]);
    const doc = await vscode.workspace.openTextDocument({ content });
    await vscode.window.showTextDocument(doc, { viewColumn: vscode.ViewColumn.Beside, preview: true });
  });

  const find = async () => {
    const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const question = await vscode.window.showInputBox({ prompt: 'What do you want to change?' });
    if (!root || !question) return;
    await run(async () => {
      const out = await codemap(root, ['find', question]);
      const items = [...out.matchAll(/^\d+\. (.*)\n {3}(\S+):(\d+)$/gm)]
        .map(([, label, file, line]) => ({ label, description: `${file}:${line}`, file, line: Number(line) }));
      if (!items.length) return vscode.window.showInformationMessage(out);
      const pick = await vscode.window.showQuickPick(items, { matchOnDescription: true });
      if (!pick) return;
      const doc = await vscode.workspace.openTextDocument(path.join(root, pick.file));
      const position = new vscode.Position(pick.line - 1, 0);
      await vscode.window.showTextDocument(doc, { selection: new vscode.Range(position, position) });
    });
  };

  // VS Code has no double-click event: a double click selects exactly one word by mouse.
  let timer;
  const selection = vscode.window.onDidChangeTextEditorSelection((event) => {
    clearTimeout(timer);
    const { document } = event.textEditor;
    const chosen = event.selections[0];
    if (event.kind !== vscode.TextEditorSelectionChangeKind.Mouse || chosen.isEmpty) return;
    const word = document.getWordRangeAtPosition(chosen.start);
    if (!word || !word.isEqual(chosen)) return;
    timer = setTimeout(show, 200); // Wait, in case the selection is still being dragged.
  });

  context.subscriptions.push(
    marker, hover, selection,
    vscode.commands.registerCommand('codemap.show', show),
    vscode.commands.registerCommand('codemap.edit', edit),
    vscode.commands.registerCommand('codemap.delete', remove),
    vscode.commands.registerCommand('codemap.approve', (target) => run(() => note(target, 'approve'))),
    vscode.commands.registerCommand('codemap.why', why),
    vscode.commands.registerCommand('codemap.find', find),
    vscode.window.onDidChangeVisibleTextEditors(markAll),
    vscode.workspace.onDidSaveTextDocument(markAll),
  );
  markAll();
}

module.exports = { activate };

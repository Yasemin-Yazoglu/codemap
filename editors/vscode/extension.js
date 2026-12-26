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
      md.isTrusted = { enabledCommands: ['codemap.edit', 'codemap.delete', 'codemap.approve'] };
      md.appendMarkdown(`**${info.name}** — ${info.file}:${info.line}\n\n`);
      if (info.stale) md.appendMarkdown('⚠ **The code changed after this was written.**\n\n');
      // appendText escapes the note, so it can never contain working links.
      if (info.text) md.appendText(info.text);
      else md.appendMarkdown('_No explanation yet._');
      const links = info.text
        ? [info.stale && link('✓ Still correct', 'codemap.approve'), link('Edit', 'codemap.edit'), link('Delete', 'codemap.delete')]
        : [link('Add explanation', 'codemap.edit')];
      links.push(link('Where is it used?', 'codemap.edit'));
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

  // One panel for everything about a function; it is reused, never "unsaved".
  let panel;
  let current;

  async function render() {
    const info = await note(current, 'get');
    const uses = await note(current, 'uses');
    const nonce = require('crypto').randomBytes(16).toString('hex');
    const places = [];
    const tree = (list) => `<ul>${list.map((u) => {
      const id = places.push(u) - 1;
      const pages = u.pages.map((p) => `<span class="page">${escapeHtml(p)}</span>`).join('');
      return `<li><a href="#" data-open="${id}"><b>${escapeHtml(u.name)}</b></a> ${pages}
<div class="where">${escapeHtml(u.file)}:${u.line}</div>
<code>${escapeHtml(u.code)}</code>${u.usedBy.length ? tree(u.usedBy) : ''}</li>`;
    }).join('')}</ul>`;
    const usedIn = uses.length ? tree(uses) : '<p class="where">No usage found in your code.</p>';

    panel.title = `codemap: ${info.name}`;
    panel.places = places;
    panel.webview.html = `<!DOCTYPE html><html><head>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'">
<style nonce="${nonce}">
body { font-family: var(--vscode-font-family); padding: 12px; }
textarea { width: 100%; box-sizing: border-box; font-family: inherit; padding: 8px; background: var(--vscode-input-background); color: var(--vscode-input-foreground); border: 1px solid var(--vscode-input-border, transparent); }
button { margin: 8px 6px 0 0; padding: 5px 14px; background: var(--vscode-button-background); color: var(--vscode-button-foreground); border: 0; cursor: pointer; }
.warn { color: var(--vscode-editorWarning-foreground); }
.where { opacity: .7; font-size: .9em; }
ul { list-style: none; padding-left: 14px; border-left: 2px solid var(--vscode-textLink-foreground); }
li { margin: 10px 0; }
.page { margin-left: 6px; padding: 1px 8px; border-radius: 8px; font-size: .8em; background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); }
</style></head><body>
<h2>${escapeHtml(info.name)}</h2>
<div class="where">${escapeHtml(info.file)}:${info.line}</div>
<h3>Explanation</h3>
${info.stale ? '<p class="warn">⚠ The code changed after this was written.</p>' : ''}
<textarea id="text" rows="10" placeholder="What does it do?">${escapeHtml(info.text || '')}</textarea>
<button data-action="set">Save</button>
${info.stale ? '<button data-action="approve">✓ Still correct</button>' : ''}
${info.text ? '<button data-action="delete">Delete</button>' : ''}
<h3>Used in</h3>
${usedIn}
<script nonce="${nonce}">
const api = acquireVsCodeApi();
document.addEventListener('click', (event) => {
  const el = event.target.closest('[data-action], [data-open]');
  if (!el) return;
  event.preventDefault();
  api.postMessage({ action: el.dataset.action || 'open', id: el.dataset.open,
    text: document.getElementById('text').value });
});
</script></body></html>`;
  }

  async function onMessage({ action, id, text }) {
    if (action === 'open') {
      const place = panel.places[Number(id)];
      const doc = await vscode.workspace.openTextDocument(path.join(current.root, place.file));
      const position = new vscode.Position(place.line - 1, 0);
      await vscode.window.showTextDocument(doc,
        { viewColumn: vscode.ViewColumn.One, selection: new vscode.Range(position, position) });
      return;
    }
    if (action === 'delete') {
      const answer = await vscode.window.showWarningMessage(
        `Delete the explanation of ${current.name}?`, { modal: true }, 'Delete');
      if (answer !== 'Delete') return;
    }
    await note(current, action, action === 'set' ? text : '');
    await render();
    markAll();
  }

  const open = (target) => run(async () => {
    current = target;
    if (!panel) {
      panel = vscode.window.createWebviewPanel('codemap', 'codemap',
        { viewColumn: vscode.ViewColumn.Beside, preserveFocus: false }, { enableScripts: true, retainContextWhenHidden: true });
      panel.onDidDispose(() => { panel = undefined; });
      panel.webview.onDidReceiveMessage((message) => run(() => onMessage(message)));
    }
    await render();
    panel.reveal(undefined, false);
  });

  const remove = (target) => run(async () => {
    const answer = await vscode.window.showWarningMessage(
      `Delete the explanation of ${target.name}?`, { modal: true }, 'Delete');
    if (answer === 'Delete') await note(target, 'delete');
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
    vscode.commands.registerCommand('codemap.edit', open),
    vscode.commands.registerCommand('codemap.delete', remove),
    vscode.commands.registerCommand('codemap.approve', (target) => run(() => note(target, 'approve'))),
    vscode.commands.registerCommand('codemap.find', find),
    vscode.window.onDidChangeVisibleTextEditors(markAll),
    vscode.workspace.onDidSaveTextDocument(markAll),
  );
  markAll();
}

module.exports = { activate };

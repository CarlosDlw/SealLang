import * as vscode from 'vscode';

/// Decides whether the closing quote is a char literal or a region name.
///
/// The editor inserts a closing `'` whenever the next character is in
/// `autoCloseBefore`, which includes `>`, `,`, and `;`. A region spells `'a`
/// and never closes, so the pair must go away exactly when the quote starts a
/// region. The check looks at what precedes the quote: `*` and `&` take a
/// region, and a name inside `<...>` is a region list.
export function registerRegionQuotes(context: vscode.ExtensionContext): void {
  const provider: vscode.OnTypeFormattingEditProvider = {
    provideOnTypeFormattingEdits(document, position, character) {
      if (character !== "'") {
        return [];
      }
      const closing = position.translate(0, 1);
      const range = new vscode.Range(position, closing);
      if (document.getText(range) !== "'") {
        return [];
      }
      if (!startsRegionName(document, position.translate(0, -1))) {
        return [];
      }
      return [vscode.TextEdit.delete(range)];
    },
  };
  context.subscriptions.push(
    vscode.languages.registerOnTypeFormattingEditProvider(
      { language: 'seal', scheme: 'file' },
      provider,
      "'",
    ),
  );
}

/// Returns `true` when the quote at `position` opens a region name.
function startsRegionName(document: vscode.TextDocument, position: vscode.Position): boolean {
  const line = document.lineAt(position.line).text;
  const before = previousSignificant(line, position.character);
  if (before === '*' || before === '&') {
    return true;
  }
  return insideRegionList(line, position.character);
}

/// Returns the last character before `index` that is not a space or a tab.
function previousSignificant(line: string, index: number): string {
  for (let cursor = index - 1; cursor >= 0; cursor -= 1) {
    const character = line[cursor];
    if (character !== ' ' && character !== '\t') {
      return character;
    }
  }
  return '';
}

/// Returns `true` when `index` sits inside an open `<...>` list.
///
/// A region list is the only place Seal writes a bare `<`. `->` closes no list,
/// and a comparison or a shift keeps the count in balance, so counting the
/// brackets on the line answers the question for every declaration Seal accepts.
function insideRegionList(line: string, index: number): boolean {
  let depth = 0;
  for (let cursor = 0; cursor < index; cursor += 1) {
    const character = line[cursor];
    if (character === '<' && line[cursor - 1] !== '-' && line[cursor - 1] !== '<') {
      depth += 1;
    } else if (character === '>' && line[cursor - 1] !== '-') {
      depth = Math.max(0, depth - 1);
    }
  }
  return depth > 0;
}

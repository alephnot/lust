"use strict";

const { spawn } = require("child_process");
const vscode = require("vscode");

class LspClient {
  constructor(bin, output) {
    this.bin = bin;
    this.output = output;
    this.nextId = 1;
    this.pending = new Map();
    this.buf = Buffer.alloc(0);
    this.proc = null;
    this.diagnostics = vscode.languages.createDiagnosticCollection("lust");
  }

  start() {
    this.proc = spawn(this.bin, ["lsp"], { stdio: ["pipe", "pipe", "pipe"] });
    this.proc.stdout.on("data", (chunk) => this._onData(chunk));
    this.proc.stderr.on("data", (chunk) => this.output.append(chunk.toString("utf8")));
    this.proc.on("exit", (code) => {
      this.output.appendLine(`lust lsp exited (${code})`);
      for (const [, reject] of this.pending.values()) reject(new Error("lust lsp exited"));
      this.pending.clear();
    });
    const rootUri = vscode.workspace.workspaceFolders?.[0]?.uri?.toString() ?? null;
    return this.request("initialize", {
      processId: process.pid,
      rootUri,
      capabilities: {},
    }).then(() => this.notify("initialized", {}));
  }

  _send(msg) {
    if (!this.proc || !this.proc.stdin.writable) return;
    const body = Buffer.from(JSON.stringify(msg), "utf8");
    const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "ascii");
    this.proc.stdin.write(Buffer.concat([header, body]));
  }

  notify(method, params) {
    this._send({ jsonrpc: "2.0", method, params });
  }

  request(method, params) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, [resolve, reject]);
      this._send({ jsonrpc: "2.0", id, method, params });
    });
  }

  _onData(chunk) {
    this.buf = Buffer.concat([this.buf, chunk]);
    for (;;) {
      const sep = this.buf.indexOf("\r\n\r\n");
      if (sep < 0) return;
      const header = this.buf.slice(0, sep).toString("ascii");
      const m = /Content-Length:\s*(\d+)/i.exec(header);
      if (!m) {
        this.buf = this.buf.slice(sep + 4);
        continue;
      }
      const len = parseInt(m[1], 10);
      const start = sep + 4;
      if (this.buf.length < start + len) return;
      const body = this.buf.slice(start, start + len).toString("utf8");
      this.buf = this.buf.slice(start + len);
      let msg;
      try {
        msg = JSON.parse(body);
      } catch {
        continue;
      }
      if (msg.id !== undefined && this.pending.has(msg.id)) {
        const [resolve, reject] = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message || "LSP error"));
        else resolve(msg.result);
      } else if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
        const uri = vscode.Uri.parse(msg.params.uri);
        const list = (msg.params.diagnostics || []).map((d) => {
          const range = new vscode.Range(
            d.range.start.line,
            d.range.start.character,
            d.range.end.line,
            d.range.end.character
          );
          const sev =
            d.severity === 1
              ? vscode.DiagnosticSeverity.Error
              : d.severity === 2
              ? vscode.DiagnosticSeverity.Warning
              : vscode.DiagnosticSeverity.Information;
          const diag = new vscode.Diagnostic(range, d.message, sev);
          diag.source = "lust";
          if (d.code !== undefined) diag.code = String(d.code);
          return diag;
        });
        this.diagnostics.set(uri, list);
      }
    }
  }

  dispose() {
    this.diagnostics.dispose();
    if (this.proc) {
      try {
        this.notify("exit", {});
        this.proc.kill();
      } catch {}
    }
  }
}

function posParam(doc, pos) {
  return {
    textDocument: { uri: doc.uri.toString() },
    position: { line: pos.line, character: pos.character },
  };
}

function toVscodeRange(r) {
  return new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character);
}

function toSymbolKind(kind) {
  switch (kind) {
    case 5: return vscode.SymbolKind.Class;
    case 10: return vscode.SymbolKind.Enum;
    case 11: return vscode.SymbolKind.Interface;
    case 14: return vscode.SymbolKind.Constant;
    case 22: return vscode.SymbolKind.EnumMember;
    case 8: return vscode.SymbolKind.Field;
    default: return vscode.SymbolKind.Function;
  }
}

function activate(context) {
  const output = vscode.window.createOutputChannel("Lust");
  const bin = vscode.workspace.getConfiguration("lust").get("serverPath", "lust");
  const client = new LspClient(bin, output);
  context.subscriptions.push(output, client);
  client.start().catch((err) => output.appendLine(`failed to start lust lsp: ${err.message}`));

  const openDoc = (doc) => {
    if (doc.languageId !== "lust") return;
    client.notify("textDocument/didOpen", {
      textDocument: {
        uri: doc.uri.toString(),
        languageId: "lust",
        version: doc.version,
        text: doc.getText(),
      },
    });
  };
  vscode.workspace.textDocuments.forEach(openDoc);
  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument(openDoc),
    vscode.workspace.onDidChangeTextDocument((ev) => {
      if (ev.document.languageId !== "lust") return;
      client.notify("textDocument/didChange", {
        textDocument: { uri: ev.document.uri.toString(), version: ev.document.version },
        contentChanges: [{ text: ev.document.getText() }],
      });
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId !== "lust") return;
      client.notify("textDocument/didClose", { textDocument: { uri: doc.uri.toString() } });
    }),
    vscode.languages.registerHoverProvider("lust", {
      async provideHover(doc, pos) {
        const res = await client.request("textDocument/hover", posParam(doc, pos));
        if (!res?.contents) return null;
        const text = typeof res.contents === "string" ? res.contents : res.contents.value || "";
        return new vscode.Hover(new vscode.MarkdownString(text));
      },
    }),
    vscode.languages.registerDefinitionProvider("lust", {
      async provideDefinition(doc, pos) {
        const res = await client.request("textDocument/definition", posParam(doc, pos));
        if (!res) return null;
        const list = Array.isArray(res) ? res : [res];
        return list.map((loc) => new vscode.Location(vscode.Uri.parse(loc.uri), toVscodeRange(loc.range)));
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("lust", {
      async provideDocumentFormattingEdits(doc, options) {
        const edits = await client.request("textDocument/formatting", {
          textDocument: { uri: doc.uri.toString() },
          options: { tabSize: options.tabSize, insertSpaces: options.insertSpaces },
        });
        return (edits || []).map((e) => vscode.TextEdit.replace(toVscodeRange(e.range), e.newText));
      },
    }),
    vscode.languages.registerCompletionItemProvider("lust", {
      async provideCompletionItems(doc, pos) {
        const res = await client.request("textDocument/completion", posParam(doc, pos));
        const items = Array.isArray(res) ? res : res?.items || [];
        return items.map((it) => {
          const ci = new vscode.CompletionItem(it.label);
          if (it.detail) ci.detail = it.detail;
          return ci;
        });
      },
    }),
    vscode.languages.registerReferenceProvider("lust", {
      async provideReferences(doc, pos, ctx) {
        const res = await client.request("textDocument/references", {
          ...posParam(doc, pos),
          context: { includeDeclaration: !!ctx.includeDeclaration },
        });
        return (res || []).map(
          (loc) => new vscode.Location(vscode.Uri.parse(loc.uri), toVscodeRange(loc.range))
        );
      },
    }),
    vscode.languages.registerTypeDefinitionProvider("lust", {
      async provideTypeDefinition(doc, pos) {
        const res = await client.request("textDocument/typeDefinition", posParam(doc, pos));
        if (!res) return null;
        const list = Array.isArray(res) ? res : [res];
        return list.map(
          (loc) => new vscode.Location(vscode.Uri.parse(loc.uri), toVscodeRange(loc.range))
        );
      },
    }),
    vscode.languages.registerImplementationProvider("lust", {
      async provideImplementation(doc, pos) {
        const res = await client.request("textDocument/implementation", posParam(doc, pos));
        if (!res) return null;
        const list = Array.isArray(res) ? res : [res];
        return list.map(
          (loc) => new vscode.Location(vscode.Uri.parse(loc.uri), toVscodeRange(loc.range))
        );
      },
    }),
    vscode.languages.registerRenameProvider("lust", {
      async provideRenameEdits(doc, pos, newName) {
        const res = await client.request("textDocument/rename", {
          ...posParam(doc, pos),
          newName,
        });
        if (!res?.changes) return null;
        const edit = new vscode.WorkspaceEdit();
        for (const [uri, list] of Object.entries(res.changes)) {
          const target = vscode.Uri.parse(uri);
          for (const te of list) {
            edit.replace(target, toVscodeRange(te.range), te.newText);
          }
        }
        return edit;
      },
    }),
    vscode.languages.registerDocumentSymbolProvider("lust", {
      async provideDocumentSymbols(doc) {
        const res = await client.request("textDocument/documentSymbol", {
          textDocument: { uri: doc.uri.toString() },
        });
        return (res || []).map((s) => {
          const range = toVscodeRange(s.range || s.location.range);
          const sel = s.selectionRange ? toVscodeRange(s.selectionRange) : range;
          return new vscode.DocumentSymbol(s.name, s.detail || "", toSymbolKind(s.kind), range, sel);
        });
      },
    }),
    vscode.languages.registerDocumentHighlightProvider("lust", {
      async provideDocumentHighlights(doc, pos) {
        const res = await client.request("textDocument/documentHighlight", posParam(doc, pos));
        return (res || []).map((h) => new vscode.DocumentHighlight(toVscodeRange(h.range)));
      },
    }),
    vscode.languages.registerFoldingRangeProvider("lust", {
      async provideFoldingRanges(doc) {
        const res = await client.request("textDocument/foldingRange", {
          textDocument: { uri: doc.uri.toString() },
        });
        return (res || []).map((f) => new vscode.FoldingRange(f.startLine, f.endLine));
      },
    }),
    vscode.languages.registerCodeLensProvider("lust", {
      async provideCodeLenses(doc) {
        const res = await client.request("textDocument/codeLens", {
          textDocument: { uri: doc.uri.toString() },
        });
        return (res || []).map((l) => new vscode.CodeLens(toVscodeRange(l.range), l.command));
      },
    }),
    vscode.languages.registerCodeActionsProvider("lust", {
      async provideCodeActions(doc, range, ctx) {
        const res = await client.request("textDocument/codeAction", {
          textDocument: { uri: doc.uri.toString() },
          range: {
            start: { line: range.start.line, character: range.start.character },
            end: { line: range.end.line, character: range.end.character },
          },
          context: { diagnostics: [] },
        });
        void ctx;
        return (res || []).map((a) => {
          const ca = new vscode.CodeAction(a.title, vscode.CodeActionKind.QuickFix);
          if (a.edit?.changes) {
            const edit = new vscode.WorkspaceEdit();
            for (const [uri, list] of Object.entries(a.edit.changes)) {
              const target = vscode.Uri.parse(uri);
              for (const te of list) {
                edit.replace(target, toVscodeRange(te.range), te.newText);
              }
            }
            ca.edit = edit;
          }
          return ca;
        });
      },
    }),
    vscode.languages.registerDocumentRangeFormattingEditProvider("lust", {
      async provideDocumentRangeFormattingEdits(doc, range) {
        const res = await client.request("textDocument/rangeFormatting", {
          textDocument: { uri: doc.uri.toString() },
          range: {
            start: { line: range.start.line, character: range.start.character },
            end: { line: range.end.line, character: range.end.character },
          },
          options: { tabSize: 2, insertSpaces: true },
        });
        return (res || []).map((e) => vscode.TextEdit.replace(toVscodeRange(e.range), e.newText));
      },
    }),
    vscode.commands.registerCommand("lust.applyHint", (uri, fixId, fnId) =>
      client.request("workspace/executeCommand", {
        command: "lust.applyHint",
        arguments: fnId ? [uri, fixId, fnId] : [uri, fixId],
      })
    ),
    vscode.commands.registerCommand("lust.applyAllHints", (uri) => {
      const target = uri || vscode.window.activeTextEditor?.document?.uri?.toString();
      if (!target) return Promise.resolve(null);
      return client.request("workspace/executeCommand", {
        command: "lust.applyAllHints",
        arguments: [target],
      });
    }),
    vscode.commands.registerCommand("lust.explainDiagnostic", async (code) => {
      const target = code || await vscode.window.showInputBox({ prompt: "Lust or rustc code (e.g. LST3502, E0382)" });
      if (!target) return null;
      const res = await client.request("workspace/executeCommand", {
        command: "lust.explainDiagnostic",
        arguments: [target],
      });
      if (res?.ok && res.explanation) {
        vscode.window.showInformationMessage(`${res.explanation.code}: ${res.explanation.summary} — ${res.explanation.advice}`);
      } else if (res?.error) {
        vscode.window.showWarningMessage(res.error);
      }
      return res;
    }),
    vscode.commands.registerCommand("lust.previewPatch", (uri, ops) =>
      client.request("workspace/executeCommand", {
        command: "lust.previewPatch",
        arguments: [uri, ops],
      })
    )
  );
}

function deactivate() {}

module.exports = { activate, deactivate };

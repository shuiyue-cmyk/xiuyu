'use strict';

// 锈语 (Xiuyu) VS Code 扩展：零 npm 依赖的轻量 LSP 客户端。
// 通过标准输入/输出与 `xiuyu-lsp`（JSON-RPC 2.0 + Content-Length 帧）通信，
// 将自动补全、悬停提示、文档格式化与实时诊断桥接到 VS Code API。

const vscode = require('vscode');
const cp = require('child_process');

const LANGUAGE_ID = 'xiuyu';

class XiuyuLspClient {
  constructor(output) {
    this.output = output;
    this.proc = null;
    this.nextId = 1;
    this.pending = new Map();
    this.incoming = Buffer.alloc(0);
    this.documents = new Map();
    this.disposables = [];
    this.initialized = false;
    this.started = false;
    this.diagnostics = vscode.languages.createDiagnosticCollection('xiuyu');
    this.disposables.push(this.diagnostics);
  }

  traceLevel() {
    return vscode.workspace.getConfiguration('xiuyu').get('lsp.trace.server', 'off');
  }

  log(message) {
    this.output.appendLine(`[${new Date().toLocaleTimeString()}] ${message}`);
  }

  start() {
    const config = vscode.workspace.getConfiguration('xiuyu');
    if (!config.get('lsp.enabled', true)) {
      this.log('xiuyu.lsp.enabled 为 false，跳过启动语言服务器。');
      return;
    }
    const command = config.get('lsp.path', 'xiuyu-lsp') || 'xiuyu-lsp';
    this.log(`启动语言服务器：${command}`);
    try {
      this.proc = cp.spawn(command, [], {
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true
      });
    } catch (err) {
      this.log(`启动失败：${err.message}`);
      vscode.window.showWarningMessage(`锈语语言服务器启动失败：${err.message}`);
      return;
    }
    this.started = true;

    this.proc.stdin.on('error', (err) => {
      this.log(`写入语言服务器失败：${err.message}`);
    });
    this.proc.stdout.on('data', (chunk) => this.onData(chunk));
    this.proc.stderr.on('data', (chunk) => {
      const text = chunk.toString('utf8').trimEnd();
      if (text) {
        this.log(`[stderr] ${text}`);
      }
    });
    this.proc.on('error', (err) => {
      this.log(`进程错误：${err.message}`);
      if (err.code === 'ENOENT') {
        vscode.window.showWarningMessage(
          '未找到 xiuyu-lsp 可执行文件。请先执行 `cargo build --release -p xiuyu-lsp`，并将其加入 PATH 或配置 `xiuyu.lsp.path`。'
        );
      }
    });
    this.proc.on('exit', (code, signal) => {
      this.log(`语言服务器已退出（code=${code}, signal=${signal}）`);
      this.proc = null;
      for (const { reject } of this.pending.values()) {
        reject(new Error('xiuyu-lsp 已退出'));
      }
      this.pending.clear();
    });

    this.registerProviders();
    this.registerDocumentListeners();
    this.initialize();
  }

  // ── JSON-RPC 帧编解码 ──

  sendMessage(message) {
    if (!this.proc || !this.proc.stdin || !this.proc.stdin.writable) {
      return;
    }
    const body = Buffer.from(JSON.stringify(message), 'utf8');
    const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii');
    const trace = this.traceLevel();
    if (trace === 'verbose' || (trace === 'messages' && message.method)) {
      this.log(`→ ${JSON.stringify(message)}`);
    }
    this.proc.stdin.write(Buffer.concat([header, body]));
  }

  sendRequest(method, params) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.sendMessage({ jsonrpc: '2.0', id, method, params });
    });
  }

  sendNotification(method, params) {
    this.sendMessage({ jsonrpc: '2.0', method, params });
  }

  onData(chunk) {
    this.incoming = Buffer.concat([this.incoming, chunk]);
    for (;;) {
      const headerEnd = this.incoming.indexOf('\r\n\r\n');
      if (headerEnd < 0) {
        return;
      }
      const headerText = this.incoming.slice(0, headerEnd).toString('ascii');
      let contentLength = -1;
      for (const line of headerText.split('\r\n')) {
        const colon = line.indexOf(':');
        if (colon > 0 && line.slice(0, colon).trim().toLowerCase() === 'content-length') {
          contentLength = parseInt(line.slice(colon + 1).trim(), 10);
        }
      }
      if (!Number.isFinite(contentLength) || contentLength < 0) {
        this.log(`收到缺少 Content-Length 的消息头，已丢弃缓冲区：${headerText}`);
        this.incoming = Buffer.alloc(0);
        return;
      }
      const messageEnd = headerEnd + 4 + contentLength;
      if (this.incoming.length < messageEnd) {
        return;
      }
      const bodyText = this.incoming.slice(headerEnd + 4, messageEnd).toString('utf8');
      this.incoming = this.incoming.slice(messageEnd);
      let message;
      try {
        message = JSON.parse(bodyText);
      } catch (err) {
        this.log(`无法解析语言服务器消息：${err.message}`);
        continue;
      }
      this.onMessage(message);
    }
  }

  onMessage(message) {
    if (this.traceLevel() === 'verbose') {
      this.log(`← ${JSON.stringify(message)}`);
    }
    if (
      message.id !== undefined &&
      !message.method &&
      (Object.prototype.hasOwnProperty.call(message, 'result') ||
        Object.prototype.hasOwnProperty.call(message, 'error'))
    ) {
      const entry = this.pending.get(message.id);
      if (entry) {
        this.pending.delete(message.id);
        if (message.error) {
          entry.reject(new Error(message.error.message || '语言服务器返回错误'));
        } else {
          entry.resolve(message.result);
        }
      }
      return;
    }
    if (message.method === 'textDocument/publishDiagnostics') {
      this.onDiagnostics(message.params);
    }
  }

  // ── 诊断 ──

  onDiagnostics(params) {
    if (!params || typeof params.uri !== 'string') {
      return;
    }
    const uri = vscode.Uri.parse(params.uri);
    const list = (params.diagnostics || []).map((d) => {
      const range = new vscode.Range(
        new vscode.Position(d.range.start.line, d.range.start.character),
        new vscode.Position(d.range.end.line, d.range.end.character)
      );
      let severity = vscode.DiagnosticSeverity.Hint;
      if (d.severity === 1) {
        severity = vscode.DiagnosticSeverity.Error;
      } else if (d.severity === 2) {
        severity = vscode.DiagnosticSeverity.Warning;
      } else if (d.severity === 3) {
        severity = vscode.DiagnosticSeverity.Information;
      }
      const diagnostic = new vscode.Diagnostic(range, d.message || '', severity);
      diagnostic.source = d.source || 'xiuyu';
      if (d.code !== undefined) {
        diagnostic.code = d.code;
      }
      return diagnostic;
    });
    this.diagnostics.set(uri, list);
  }

  // ── 初始化与能力注册 ──

  initialize() {
    const folders = vscode.workspace.workspaceFolders || [];
    const rootUri = folders.length > 0 ? folders[0].uri.toString() : null;
    this.sendRequest('initialize', {
      processId: process.pid,
      rootUri,
      capabilities: {
        textDocument: {
          synchronization: { dynamicRegistration: false },
          completion: {
            completionItem: {
              snippetSupport: false,
              documentationFormat: ['markdown', 'plaintext']
            }
          },
          hover: { contentFormat: ['markdown', 'plaintext'] },
          formatting: { dynamicRegistration: false },
          publishDiagnostics: { relatedInformation: false }
        }
      },
      clientInfo: { name: 'xiuyu-vscode', version: '0.1.0' }
    })
      .then(() => {
        this.initialized = true;
        this.sendNotification('initialized', {});
        for (const document of vscode.workspace.textDocuments) {
          if (document.languageId === LANGUAGE_ID) {
            this.didOpen(document);
          }
        }
      })
      .catch((err) => {
        this.log(`initialize 失败：${err.message}`);
      });
  }

  registerDocumentListeners() {
    this.disposables.push(
      vscode.workspace.onDidOpenTextDocument((document) => {
        if (document.languageId === LANGUAGE_ID) {
          this.didOpen(document);
        }
      })
    );
    this.disposables.push(
      vscode.workspace.onDidChangeTextDocument((event) => this.didChange(event))
    );
    this.disposables.push(
      vscode.workspace.onDidSaveTextDocument((document) => this.didSave(document))
    );
    this.disposables.push(
      vscode.workspace.onDidCloseTextDocument((document) => this.didClose(document))
    );
  }

  didOpen(document) {
    if (!this.initialized) {
      // 初始化完成后会统一打开已存在的文档。
      return;
    }
    const uri = document.uri.toString();
    if (this.documents.has(uri)) {
      return;
    }
    this.documents.set(uri, document.version);
    this.sendNotification('textDocument/didOpen', {
      textDocument: {
        uri,
        languageId: LANGUAGE_ID,
        version: document.version,
        text: document.getText()
      }
    });
  }

  didChange(event) {
    const document = event.document;
    if (document.languageId !== LANGUAGE_ID) {
      return;
    }
    const uri = document.uri.toString();
    if (!this.documents.has(uri)) {
      this.didOpen(document);
      return;
    }
    this.documents.set(uri, document.version);
    this.sendNotification('textDocument/didChange', {
      textDocument: { uri, version: document.version },
      contentChanges: [{ text: document.getText() }]
    });
  }

  didSave(document) {
    if (document.languageId !== LANGUAGE_ID) {
      return;
    }
    const uri = document.uri.toString();
    if (!this.documents.has(uri)) {
      return;
    }
    this.sendNotification('textDocument/didSave', {
      textDocument: { uri },
      text: document.getText()
    });
  }

  didClose(document) {
    if (document.languageId !== LANGUAGE_ID) {
      return;
    }
    const uri = document.uri.toString();
    if (!this.documents.has(uri)) {
      return;
    }
    this.documents.delete(uri);
    this.sendNotification('textDocument/didClose', { textDocument: { uri } });
    this.diagnostics.delete(document.uri);
  }

  async requestInDocument(method, document, position) {
    try {
      return await this.sendRequest(method, {
        textDocument: { uri: document.uri.toString() },
        position: { line: position.line, character: position.character }
      });
    } catch (err) {
      this.log(`${method} 请求失败：${err.message}`);
      return null;
    }
  }

  completionKind(kind) {
    const map = {
      3: vscode.CompletionItemKind.Function,
      7: vscode.CompletionItemKind.Class,
      8: vscode.CompletionItemKind.Interface,
      13: vscode.CompletionItemKind.Enum,
      14: vscode.CompletionItemKind.Keyword,
      21: vscode.CompletionItemKind.Constant,
      22: vscode.CompletionItemKind.Struct
    };
    return map[kind] || vscode.CompletionItemKind.Text;
  }

  toCompletionItem(item) {
    const completion = new vscode.CompletionItem(item.label || '', this.completionKind(item.kind));
    if (item.detail) {
      completion.detail = item.detail;
    }
    if (item.documentation) {
      const value =
        typeof item.documentation === 'string' ? item.documentation : item.documentation.value;
      completion.documentation = new vscode.MarkdownString(value || '');
    }
    if (item.sortText) {
      completion.sortText = item.sortText;
    }
    if (item.insertText) {
      completion.insertText = item.insertText;
    }
    return completion;
  }

  registerProviders() {
    this.disposables.push(
      vscode.languages.registerCompletionItemProvider(
        LANGUAGE_ID,
        {
          provideCompletionItems: async (document, position) => {
            const result = await this.requestInDocument(
              'textDocument/completion',
              document,
              position
            );
            if (!Array.isArray(result)) {
              return [];
            }
            return new vscode.CompletionList(result.map((item) => this.toCompletionItem(item)), false);
          }
        },
        '.',
        ':'
      )
    );

    this.disposables.push(
      vscode.languages.registerHoverProvider(LANGUAGE_ID, {
        provideHover: async (document, position) => {
          const result = await this.requestInDocument('textDocument/hover', document, position);
          if (!result || !result.contents) {
            return undefined;
          }
          const markdown =
            typeof result.contents === 'string'
              ? result.contents
              : result.contents.value || '';
          const contents = new vscode.MarkdownString(markdown);
          if (result.range) {
            const range = new vscode.Range(
              new vscode.Position(result.range.start.line, result.range.start.character),
              new vscode.Position(result.range.end.line, result.range.end.character)
            );
            return new vscode.Hover(contents, range);
          }
          return new vscode.Hover(contents);
        }
      })
    );

    this.disposables.push(
      vscode.languages.registerDocumentFormattingEditProvider(LANGUAGE_ID, {
        provideDocumentFormattingEdits: async (document) => {
          try {
            const edits = await this.sendRequest('textDocument/formatting', {
              textDocument: { uri: document.uri.toString() },
              options: { tabSize: 4, insertSpaces: true }
            });
            if (!Array.isArray(edits)) {
              return [];
            }
            return edits.map(
              (edit) =>
                new vscode.TextEdit(
                  new vscode.Range(
                    new vscode.Position(edit.range.start.line, edit.range.start.character),
                    new vscode.Position(edit.range.end.line, edit.range.end.character)
                  ),
                  edit.newText
                )
            );
          } catch (err) {
            this.log(`格式化失败：${err.message}`);
            return [];
          }
        }
      })
    );
  }

  async stop() {
    if (this.proc && this.proc.exitCode === null) {
      const proc = this.proc;
      try {
        await Promise.race([
          this.sendRequest('shutdown', null),
          new Promise((resolve) => setTimeout(resolve, 1000))
        ]);
        this.sendNotification('exit', null);
      } catch (_err) {
        // 关闭阶段的错误无需上报。
      }
      setTimeout(() => {
        if (proc.exitCode === null) {
          proc.kill();
        }
      }, 500);
    }
    for (const disposable of this.disposables) {
      disposable.dispose();
    }
    this.disposables = [];
    this.documents.clear();
  }
}

let client = null;

function activate(context) {
  const output = vscode.window.createOutputChannel('锈语语言服务器 (xiuyu-lsp)');
  context.subscriptions.push(output);
  client = new XiuyuLspClient(output);
  client.start();
  context.subscriptions.push({
    dispose: () => {
      if (client) {
        const current = client;
        client = null;
        current.stop();
      }
    }
  });
}

function deactivate() {
  if (client) {
    const current = client;
    client = null;
    return current.stop();
  }
  return undefined;
}

module.exports = { activate, deactivate };

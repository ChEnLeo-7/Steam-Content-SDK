'use strict';

const http = require('node:http');

const HOST = '127.0.0.1';
const DEFAULT_DELAYS_MS = Object.freeze({
  headers: 80,
  firstByte: 80,
  bodyStall: 80,
  chunk: 20,
});

const BODIES = Object.freeze({
  success: 'fault-harness-success\n',
  delayedHeaders: 'delayed-headers-body\n',
  delayedFirstByte: 'delayed-first-byte-body\n',
  bodyStallParts: Object.freeze(['body-before-stall|', 'body-after-stall\n']),
  truncationFull: 'truncation-complete-body\n',
  truncationSent: 'truncated-',
  wrongContentLength: 'wrong-content-length-body\n',
  chunks: Object.freeze(['chunk-00|', 'chunk-01|', 'chunk-02\n']),
});

function writeText(response, statusCode, body, headers = {}) {
  response.writeHead(statusCode, {
    'Content-Type': 'text/plain; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    Connection: 'close',
    ...headers,
  });
  response.end(body);
}

function parseStatusCode(url) {
  const rawCode = url.searchParams.get('code');
  if (!rawCode || !/^\d{3}$/.test(rawCode)) {
    return null;
  }

  const code = Number(rawCode);
  return code >= 400 && code <= 599 ? code : null;
}

function createFaultServer(options = {}) {
  const delays = { ...DEFAULT_DELAYS_MS, ...options.delays };
  const timers = new Set();
  const sockets = new Set();

  function schedule(callback, delayMs) {
    const timer = setTimeout(() => {
      timers.delete(timer);
      callback();
    }, delayMs);
    timers.add(timer);
  }

  const server = http.createServer((request, response) => {
    if (request.method !== 'GET') {
      writeText(response, 405, 'method-not-allowed\n', { Allow: 'GET' });
      return;
    }

    const url = new URL(request.url, `http://${HOST}`);

    switch (url.pathname) {
      case '/success':
        writeText(response, 200, BODIES.success);
        break;

      case '/redirect-to-success':
        writeText(response, 302, '', { Location: 'https://redirect.test/success' });
        break;

      case '/relative-redirect':
        writeText(response, 302, '', { Location: '../success' });
        break;

      case '/redirect-loop-a':
        writeText(response, 302, '', { Location: '/redirect-loop-b' });
        break;

      case '/redirect-loop-b':
        writeText(response, 302, '', { Location: '/redirect-loop-a' });
        break;

      case '/redirect-http-downgrade':
        writeText(response, 302, '', { Location: 'http://redirect.test/success' });
        break;

      case '/redirect-unbound-host':
        writeText(response, 302, '', { Location: 'https://unbound.test/success' });
        break;

      case '/delayed-headers':
        schedule(() => writeText(response, 200, BODIES.delayedHeaders), delays.headers);
        break;

      case '/delayed-first-byte':
        response.writeHead(200, {
          'Content-Type': 'text/plain; charset=utf-8',
          'Content-Length': Buffer.byteLength(BODIES.delayedFirstByte),
          Connection: 'close',
        });
        response.flushHeaders();
        schedule(() => response.end(BODIES.delayedFirstByte), delays.firstByte);
        break;

      case '/body-stall': {
        const [beforeStall, afterStall] = BODIES.bodyStallParts;
        response.writeHead(200, {
          'Content-Type': 'text/plain; charset=utf-8',
          'Content-Length': Buffer.byteLength(beforeStall) + Buffer.byteLength(afterStall),
          Connection: 'close',
        });
        response.write(beforeStall);
        schedule(() => response.end(afterStall), delays.bodyStall);
        break;
      }

      case '/truncation':
        response.writeHead(200, {
          'Content-Type': 'text/plain; charset=utf-8',
          'Content-Length': Buffer.byteLength(BODIES.truncationFull),
          Connection: 'close',
        });
        response.write(BODIES.truncationSent);
        response.socket.destroy();
        break;

      case '/wrong-content-length':
        response.writeHead(200, {
          'Content-Type': 'text/plain; charset=utf-8',
          'Content-Length': Buffer.byteLength(BODIES.wrongContentLength) + 7,
          Connection: 'close',
        });
        response.end(BODIES.wrongContentLength);
        break;

      case '/status': {
        const statusCode = parseStatusCode(url);
        if (statusCode === null) {
          writeText(response, 400, 'code-must-be-400-through-599\n');
          break;
        }
        writeText(response, statusCode, `status-${statusCode}\n`);
        break;
      }

      case '/chunked': {
        response.writeHead(200, {
          'Content-Type': 'text/plain; charset=utf-8',
          'Transfer-Encoding': 'chunked',
          Connection: 'close',
        });
        let index = 0;
        const writeNextChunk = () => {
          if (index === BODIES.chunks.length) {
            response.end();
            return;
          }
          response.write(BODIES.chunks[index]);
          index += 1;
          schedule(writeNextChunk, delays.chunk);
        };
        writeNextChunk();
        break;
      }

      case '/range': {
        if (request.headers.range !== 'bytes=0-2') {
          writeText(response, 416, 'range-required\n');
          break;
        }
        response.writeHead(206, {
          'Content-Type': 'application/octet-stream',
          'Content-Length': 3,
          'Content-Range': 'bytes 0-2/3',
          Connection: 'close',
        });
        response.end('raw');
        break;
      }

      default:
        writeText(response, 404, 'not-found\n');
    }
  });

  server.on('connection', (socket) => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
  });

  async function start(port = 0, host = HOST) {
    if (host !== HOST) {
      throw new Error(`HTTP fault server only permits ${HOST}`);
    }

    await new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(port, host, () => {
        server.removeListener('error', reject);
        resolve();
      });
    });

    const address = server.address();
    return `http://${address.address}:${address.port}`;
  }

  async function close() {
    for (const timer of timers) {
      clearTimeout(timer);
    }
    timers.clear();
    for (const socket of sockets) {
      socket.destroy();
    }
    if (server.listening) {
      await new Promise((resolve) => server.close(resolve));
    }
  }

  return { server, start, close, delays };
}

async function runCli() {
  const portArgument = process.argv[2] ?? '0';
  if (!/^\d+$/.test(portArgument) || Number(portArgument) > 65535) {
    throw new Error('port must be an integer from 0 through 65535');
  }

  const harness = createFaultServer();
  const origin = await harness.start(Number(portArgument));
  process.stdout.write(`${origin}\n`);

  let closing = false;
  const shutDown = async () => {
    if (closing) return;
    closing = true;
    await harness.close();
  };
  process.once('SIGINT', shutDown);
  process.once('SIGTERM', shutDown);
}

if (require.main === module) {
  runCli().catch((error) => {
    process.stderr.write(`${error.stack ?? error}\n`);
    process.exitCode = 1;
  });
}

module.exports = { BODIES, DEFAULT_DELAYS_MS, HOST, createFaultServer };

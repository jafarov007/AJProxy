// Two sites that take WebSockets inside of HTTP/2 connections. `both.test`
// also speaks HTTP/1.1, `only.test` does not. What they were asked goes to
// the same log as the requests of site.py.

import { createHash } from 'node:crypto';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { createSecureServer } from 'node:http2';

const folder = process.argv[2];
const PAGE = `<!doctype html><title>It works</title><h1>Welcome inside</h1><script>
const socket = new WebSocket('wss://' + location.host + '/socket');
const tell = what => fetch('/told?' + encodeURIComponent(what));
socket.onopen = () => socket.send('x'.repeat(100000));
socket.onerror = () => tell('error');
socket.onmessage = async event => {
  if (event.data.length > 100) return socket.send('small');
  // Others can use the connection at the same time.
  const words = await Promise.all([...Array(20).keys()].map(i => fetch('/word/' + i).then(r => r.text())));
  tell(event.data + ' ' + words.join(''));
};
</script>`;

function note(entry) {
  appendFileSync(folder + '/requests.log', JSON.stringify({ agent: '', body: '', ...entry }) + '\n');
}

function echo(stream) {
  let waiting = Buffer.alloc(0);
  stream.on('error', () => {});
  stream.on('data', data => {
    waiting = Buffer.concat([waiting, data]);
    while (waiting.length >= 2) {
      let [size, at] = [waiting[1] & 127, 2];
      if (size === 126 && waiting.length >= 4) [size, at] = [waiting.readUInt16BE(2), 4];
      if (size === 127 && waiting.length >= 10) [size, at] = [Number(waiting.readBigUInt64BE(2)), 10];
      if (size > 125 && at === 2 || waiting.length < at + 4 + size) return;
      const mask = waiting.subarray(at, at + 4);
      const text = waiting.subarray(at + 4, at + 4 + size).map((byte, i) => byte ^ mask[i % 4]);
      const [kind, isWhole] = [waiting[0] & 15, waiting[0] >> 7];
      waiting = waiting.subarray(at + 4 + size);
      if (kind === 8) return stream.end(Buffer.concat([Buffer.from([0x88, text.length]), text]));
      const head = Buffer.alloc(size < 126 ? 2 : size < 65536 ? 4 : 10);
      head[0] = isWhole << 7 | kind;
      head[1] = size < 126 ? size : size < 65536 ? 126 : 127;
      if (head.length === 4) head.writeUInt16BE(size, 2);
      if (head.length === 10) head.writeBigUInt64BE(BigInt(size), 2);
      stream.write(Buffer.concat([head, text]));
    }
  });
}

for (const [host, address, allowHTTP1] of [['both.test', '127.0.0.2', true], ['only.test', '127.0.0.3', false]]) {
  const server = createSecureServer({
    key: readFileSync(folder + '/site.key'), cert: readFileSync(folder + '/site.crt'),
    allowHTTP1, settings: { enableConnectProtocol: true },
  });
  // Browsers leave whenever they like.
  server.on('sessionError', () => {});
  server.on('secureConnection', socket => socket.on('error', () => {}));
  server.on('connection', socket => socket.on('error', () => {}));
  server.on('stream', (stream, headers) => {
    const [method, path, protocol] = [headers[':method'], headers[':path'], headers[':protocol']];
    note({ method, path, host, version: '2', protocol, agent: headers['user-agent'] });
    stream.on('error', () => {});
    if (protocol === 'websocket') {
      stream.respond({ ':status': 200 });
      return echo(stream);
    }
    stream.respond({ ':status': 200, 'content-type': path === '/' ? 'text/html' : 'text/plain' });
    stream.end(path === '/' ? PAGE : 'w');
  });
  server.on('request', (request, response) => {
    if (request.httpVersionMajor > 1) return;
    note({ method: request.method, path: request.url, host, version: '1.1', agent: request.headers['user-agent'] });
    response.setHeader('content-type', request.url === '/' ? 'text/html' : 'text/plain');
    response.end(request.url === '/' ? PAGE : 'w');
  });
  // Without this, the server ends every CONNECT on its own.
  server.on('connect', () => {});
  server.on('upgrade', (request, socket) => {
    note({ method: request.method, path: request.url, host, version: '1.1', protocol: 'websocket' });
    const key = request.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
    socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n' +
      `Sec-WebSocket-Accept: ${createHash('sha1').update(key).digest('base64')}\r\n\r\n`);
    echo(socket);
  });
  await new Promise(resolve => server.listen(443, address, resolve));
}
writeFileSync(folder + '/site2.ready', '');

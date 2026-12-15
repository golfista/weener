"""A deliberately bad network for testing weener (2026-12-14; user: "a test against a simulated bad
connection"). A local HTTPS proxy (HTTP CONNECT tunnels) on 127.0.0.1 that adds latency, limits
bandwidth and can cut the network for a while, like a dropping Wi-Fi.

  py tools/badnet.py --port 18080 --latency-ms 300 --rate-kbps 300 --outage-at 20 --outage-for 30

Point weener's legendary at it on a dev install with <weener>\\data\\net-test.json:
  { "proxy": "http://127.0.0.1:18080" }
(remove the file afterwards). Only listens on 127.0.0.1; tunnels only port 443. Logs connections,
cuts and byte counts, never contents (they're TLS anyway).
"""
import argparse
import asyncio
import time

START = time.monotonic()
ARGS = None
live = set()


def now():
    return time.monotonic() - START


def in_outage():
    return ARGS.outage_for > 0 and ARGS.outage_at <= now() < ARGS.outage_at + ARGS.outage_for


def log(msg):
    print(f"[{now():7.1f}s] {msg}", flush=True)


async def pipe(reader, writer, limit_bps, counter, name):
    try:
        while True:
            data = await reader.read(16384)
            if not data:
                break
            if in_outage():
                raise ConnectionResetError("outage")
            if ARGS.latency_ms:
                await asyncio.sleep(ARGS.latency_ms / 1000 / 4)
            writer.write(data)
            await writer.drain()
            counter[name] += len(data)
            if limit_bps:
                await asyncio.sleep(len(data) / limit_bps)
    except Exception:
        pass
    finally:
        try:
            writer.close()
        except Exception:
            pass


async def handle(creader, cwriter):
    head = await creader.readuntil(b"\r\n\r\n")
    line = head.split(b"\r\n", 1)[0].decode("latin-1")
    parts = line.split()
    if len(parts) < 2 or parts[0] != "CONNECT" or not parts[1].endswith(":443"):
        cwriter.write(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
        cwriter.close()
        return
    host, port = parts[1].rsplit(":", 1)
    if in_outage():
        log(f"refused {host} (outage)")
        cwriter.write(b"HTTP/1.1 503 Service Unavailable\r\n\r\n")
        cwriter.close()
        return
    if ARGS.latency_ms:
        await asyncio.sleep(ARGS.latency_ms / 1000)
    try:
        sreader, swriter = await asyncio.wait_for(asyncio.open_connection(host, int(port)), 20)
    except Exception as e:
        log(f"couldn't reach {host}: {type(e).__name__}")
        cwriter.write(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
        cwriter.close()
        return
    cwriter.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
    await cwriter.drain()
    counter = {"down": 0, "up": 0}
    limit = ARGS.rate_kbps * 1024 if ARGS.rate_kbps else 0
    log(f"tunnel {host}")
    t = asyncio.gather(pipe(sreader, cwriter, limit, counter, "down"), pipe(creader, swriter, 0, counter, "up"))
    live.add(t)
    try:
        await t
    finally:
        live.discard(t)
        log(f"closed {host}: {counter['down'] // 1024} KB down{' (cut by outage)' if in_outage() else ''}")


async def outage_watch():
    was = False
    while True:
        o = in_outage()
        if o != was:
            log("OUTAGE START: tunnels cut, new connections refused" if o else "OUTAGE END: network back")
            was = o
        await asyncio.sleep(0.2)


async def main():
    server = await asyncio.start_server(handle, "127.0.0.1", ARGS.port)
    log(f"bad network on 127.0.0.1:{ARGS.port}: latency {ARGS.latency_ms} ms, rate {ARGS.rate_kbps or 'unlimited'} KB/s per connection, outage {ARGS.outage_at}-{ARGS.outage_at + ARGS.outage_for} s")
    asyncio.create_task(outage_watch())
    async with server:
        if ARGS.run_for:
            await asyncio.sleep(ARGS.run_for)
        else:
            await server.serve_forever()


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=18080)
    ap.add_argument("--latency-ms", type=int, default=300)
    ap.add_argument("--rate-kbps", type=int, default=0)
    ap.add_argument("--outage-at", type=float, default=0)
    ap.add_argument("--outage-for", type=float, default=0)
    ap.add_argument("--run-for", type=float, default=0)
    ARGS = ap.parse_args()
    asyncio.run(main())

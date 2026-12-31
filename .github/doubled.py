import hashlib, http.server, json, os, pathlib, subprocess, sys, threading, time, urllib.parse, urllib.request

QBIT, XSEED = sys.argv[1], sys.argv[2]
ROOT = pathlib.Path("/tmp/probe")
NAME = "Probe.Film.2010.1080p.WEB.H264-GRP"
KEY = "k" * 32
PORT = 9797


def coded(value):
    if isinstance(value, int):
        return b"i%de" % value
    if isinstance(value, str):
        value = value.encode()
    if isinstance(value, bytes):
        return b"%d:%s" % (len(value), value)
    if isinstance(value, list):
        return b"l" + b"".join(map(coded, value)) + b"e"
    return b"d" + b"".join(coded(k) + coded(v) for k, v in sorted(value.items())) + b"e"


def torrent(data, tracker, source, piece):
    pieces = b"".join(hashlib.sha1(data[i:i + piece]).digest() for i in range(0, len(data), piece))
    info = {"name": NAME + ".mkv", "length": len(data), "piece length": piece, "pieces": pieces, "private": 1, "source": source}
    return hashlib.sha1(coded(info)).hexdigest(), coded({"announce": f"https://{tracker}.example/announce/x", "info": info})


for one in ("data/torrents", "data/links", "qbit/qBittorrent", "xseed"):
    (ROOT / one).mkdir(parents=True, exist_ok=True)
data = os.urandom(1 << 20) * 60
(ROOT / "data/torrents" / (NAME + ".mkv")).write_bytes(data)
held = torrent(data, "one", "ONE", 1 << 18)
again = torrent(data, "one", "ONE-2", 1 << 19)
other = torrent(data, "two", "TWO", 1 << 18)
offered = {"one": again, "two": other}
print("held on one", held[0], "\noffered on one", again[0], "\noffered on two", other[0])


class Indexer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        which = url.path.strip("/").split("/")[0]
        asked = urllib.parse.parse_qs(url.query)
        kind = "application/x-bittorrent"
        if url.path.endswith(".torrent"):
            body = offered[which][1]
        else:
            kind = "application/xml"
            print("  indexer", which, asked.get("t"), asked.get("q"), flush=True)
            if asked.get("t") == ["caps"]:
                body = ('<?xml version="1.0"?><caps><server title="%s"/><limits max="100" default="100"/><searching><search available="yes" supportedParams="q"/>'
                        '<movie-search available="yes" supportedParams="q"/><tv-search available="yes" supportedParams="q,season,ep"/></searching>'
                        '<categories><category id="2000" name="Movies"/><category id="5000" name="TV"/></categories></caps>' % which).encode()
            else:
                link = f"http://127.0.0.1:{PORT}/{which}/{which}.torrent"
                body = ('<?xml version="1.0"?><rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><title>%s</title><item>'
                        '<title>%s</title><guid>%s</guid><prowlarrindexer id="1">%s</prowlarrindexer><link>%s</link><size>%d</size>'
                        '<pubDate>Thu, 31 Dec 2026 00:00:00 +0000</pubDate><category>2000</category></item></channel></rss>'
                        % (which, NAME, link, which, link, len(data))).encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Indexer).serve_forever, daemon=True).start()


def docker(*a):
    return subprocess.run(["docker", *a], capture_output=True, text=True)


(ROOT / "qbit/qBittorrent/qBittorrent.conf").write_text(
    "[LegalNotice]\nAccepted=true\n[BitTorrent]\nSession\\DefaultSavePath=/data/torrents\nSession\\DHTEnabled=false\n"
    "[Preferences]\nWebUI\\Port=8080\nWebUI\\AuthSubnetWhitelistEnabled=true\nWebUI\\AuthSubnetWhitelist=127.0.0.0/8\nWebUI\\LocalHostAuth=false\n")
(ROOT / "xseed/config.js").write_text("module.exports = " + json.dumps({
    "apiKey": KEY, "torznab": [f"http://127.0.0.1:{PORT}/{one}/api?apikey=x" for one in ("one", "two")],
    "torrentClients": ["qbittorrent:http://probe:probe@127.0.0.1:8080"], "useClientTorrents": True,
    "action": "inject", "linkDirs": ["/data/links"], "linkType": "hardlink", "matchMode": "flexible",
    "delay": 30, "outputDir": None, "skipRecheck": True, "port": 2468}) + ";\n")
subprocess.run(["sudo", "chown", "-R", "1000:1000", str(ROOT)], check=True)
subprocess.run(["sudo", "chmod", "-R", "a+rwX", str(ROOT)], check=True)
print("qbit", docker("run", "-d", "--name", "qbit", "--network", "host", "-e", "PUID=1000", "-e", "PGID=1000", "-e", "WEBUI_PORT=8080",
                     "-v", f"{ROOT}/qbit:/config", "-v", f"{ROOT}/data:/data", QBIT).stderr[-300:])


def ask(url, body=None, kind=None):
    req = urllib.request.Request(url, data=body, headers={"Content-Type": kind} if kind else {})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace")[:300]
    except Exception as e:
        return 0, str(e)


def listed():
    code, got = ask("http://127.0.0.1:8080/api/v2/torrents/info")
    return [(t["hash"], t["state"], round(t["progress"], 2), t.get("tracker") or t.get("magnet_uri", "")[-40:], t["save_path"], t["category"]) for t in json.loads(got)] if code == 200 else (code, got[:200])


for _ in range(60):
    if ask("http://127.0.0.1:8080/api/v2/app/version")[0] == 200:
        break
    time.sleep(2)
print("version", ask("http://127.0.0.1:8080/api/v2/app/version"))
edge = "probe-edge"
form = b""
for name, value in (("savepath", b"/data/torrents"), ("skip_checking", b"true")):
    form += b"--%s\r\nContent-Disposition: form-data; name=\"%s\"\r\n\r\n%s\r\n" % (edge.encode(), name.encode(), value)
form += b"--%s\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"held.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n%s\r\n--%s--\r\n" % (edge.encode(), held[1], edge.encode())
print("added", ask("http://127.0.0.1:8080/api/v2/torrents/add", form, f"multipart/form-data; boundary={edge}"))
time.sleep(8)
print("before", listed())
print("cross-seed", docker("run", "-d", "--name", "xseed", "--network", "host", "--user", "1000:1000", "-v", f"{ROOT}/xseed:/config", "-v", f"{ROOT}/data:/data", XSEED, "daemon").stderr[-300:])
for _ in range(60):
    if ask("http://127.0.0.1:2468/api/ping")[0] == 200:
        break
    time.sleep(2)
time.sleep(20)
print("asked", ask(f"http://127.0.0.1:2468/api/webhook?apikey={KEY}", urllib.parse.urlencode({"infoHash": held[0], "ignoreCrossSeeds": "false"}).encode(), "application/x-www-form-urlencoded"))
for _ in range(20):
    time.sleep(10)
    if len(listed()) >= 3:
        break
now = listed()
print("after")
for one in now:
    print("  ", one)
have = {one[0] for one in now}
print("CONTROL, another tracker's torrent added:", other[0] in have)
print("SECOND ON THE SAME TRACKER ADDED:", again[0] in have)
print(docker("logs", "xseed").stdout[-6000:])

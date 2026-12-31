import base64, hashlib, http.server, json, os, pathlib, secrets, shutil, subprocess, sys, threading, time, urllib.parse, urllib.request, urllib.error

KIND, CLIENT, XSEED, ADAPTER = sys.argv[1:5]
NAME = "Probe.Film.2010.1080p.WEB.H264-GRP"
KEY, TOKEN, APIKEY, PW = (secrets.token_hex(16) for _ in range(4))
FEEDS, PORT = 9797, 8081
ROOT = pathlib.Path("/tmp/probe")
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


def sudo(*a):
    return subprocess.run(["sudo", *a], check=True)


def docker(*a):
    return subprocess.run(["docker", *a], capture_output=True, text=True)


def ask(url, body=None, heads=None):
    req = urllib.request.Request(url, data=body, headers=heads or {})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read().decode(errors="replace"), r.headers
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace")[:300], e.headers
    except Exception as e:
        return 0, str(e), {}


def pack(folder, files, tracker, source, piece=1 << 18):
    whole = b"".join(body for _, body in files)
    pieces = b"".join(hashlib.sha1(whole[i:i + piece]).digest() for i in range(0, len(whole), piece))
    info = {"name": folder, "files": [{"length": len(body), "path": [name]} for name, body in files], "piece length": piece, "pieces": pieces, "private": 1, "source": source}
    return hashlib.sha1(coded(info)).hexdigest(), coded({"announce": f"https://{tracker}.example/announce/x", "info": info})


for one in ("data/downloads/complete", "data/downloads/cross-seed", "client", "xseed", "rehearsal", "adapter"):
    (ROOT / one).mkdir(parents=True, exist_ok=True)
data = os.urandom(1 << 20) * 60
(ROOT / "data/downloads/complete" / (NAME + ".mkv")).write_bytes(data)
held, again, other, third = (torrent(data, *a) for a in (("one", "ONE", 1 << 18), ("one", "ONE-2", 1 << 19), ("two", "TWO", 1 << 18), ("three", "THREE", 1 << 18)))
offered = {"one": again, "two": other}


class Indexer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        which = url.path.strip("/").split("/")[0]
        asked = urllib.parse.parse_qs(url.query)
        kind = "application/xml"
        if url.path.endswith(".torrent"):
            kind, body = "application/x-bittorrent", offered[which][1]
        elif asked.get("t") == ["caps"]:
            body = ('<?xml version="1.0"?><caps><server title="%s"/><limits max="100" default="100"/><searching><search available="yes" supportedParams="q"/>'
                    '<movie-search available="yes" supportedParams="q"/></searching><categories><category id="2000" name="Movies"/></categories></caps>' % which).encode()
        else:
            print("  indexer", which, asked.get("q"), flush=True)
            link = f"http://127.0.0.1:{FEEDS}/{which}/{offered[which][0]}.torrent"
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


threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", FEEDS), Indexer).serve_forever, daemon=True).start()
subprocess.run("echo '127.0.0.1 cross-seed cross-seed-adapter cross-seed-rehearsal client' | sudo tee -a /etc/hosts >/dev/null", shell=True, check=True)
for one in ("xseed", "rehearsal"):
    text = pathlib.Path("config/cross-seed/config.js").read_text().replace("{{secret:upstream-key}}", APIKEY)
    (ROOT / one / "config.js").write_text(text)
(ROOT / "adapter/lemonfiber.key").write_text(KEY)
(ROOT / "adapter/upstream.json").write_text(json.dumps({"api_key": APIKEY, "token": TOKEN}))
extra = []
if KIND == "qbittorrent":
    (ROOT / "client/qBittorrent").mkdir()
    salt = os.urandom(16)
    made = hashlib.pbkdf2_hmac("sha512", PW.encode(), salt, 100000)
    said = base64.b64encode(salt).decode() + ":" + base64.b64encode(made).decode()
    (ROOT / "client/qBittorrent/qBittorrent.conf").write_text(
        "[LegalNotice]\nAccepted=true\n[BitTorrent]\nSession\\DefaultSavePath=/data/downloads/complete\nSession\\DHTEnabled=false\n"
        f"[Preferences]\nWebUI\\Port={PORT}\nWebUI\\Username=probe\nWebUI\\LocalHostAuth=true\nWebUI\\Password_PBKDF2=\"@ByteArray({said})\"\n")
    extra = ["-e", f"WEBUI_PORT={PORT}"]
else:
    PORT = 9091
    extra = ["-e", "USER=probe", "-e", f"PASS={PW}"]
for one in ("rehearsal", "data"):
    sudo("mkdir", "-p", f"/{one}")
    sudo("mount", "--bind", str(ROOT / one), f"/{one}")
sudo("chown", "-R", "1000:1000", str(ROOT))
sudo("chmod", "-R", "a+rwX", str(ROOT))
docker("run", "-d", "--name", "client", "--network", "host", "-e", "PUID=1000", "-e", "PGID=1000", *extra,
       "-v", f"{ROOT}/client:/config", "-v", f"{ROOT}/data:/data", CLIENT)


class Client:
    session = {}

    def rpc(self, method, arguments):
        pair = base64.b64encode(f"probe:{PW}".encode()).decode()
        for _ in range(2):
            code, body, heads = ask(f"http://127.0.0.1:{PORT}/transmission/rpc", json.dumps({"method": method, "arguments": arguments}).encode(),
                                    {"Authorization": f"Basic {pair}"} | self.session)
            if code != 409:
                break
            self.session = {"X-Transmission-Session-Id": heads["X-Transmission-Session-Id"]}
        return json.loads(body) if code == 200 else {"result": f"{code} {body[:80]}"}

    def up(self):
        for _ in range(60):
            if KIND == "transmission":
                if self.rpc("session-get", {})["result"] == "success":
                    return True
            else:
                form = urllib.parse.urlencode({"username": "probe", "password": PW}).encode()
                code, body, heads = ask(f"http://127.0.0.1:{PORT}/api/v2/auth/login", form, {"Content-Type": "application/x-www-form-urlencoded"})
                if code in (200, 204) and heads.get("Set-Cookie"):
                    self.session = {"Cookie": heads["Set-Cookie"].split(";")[0]}
                    return True
            time.sleep(2)
        return False

    def add(self, metainfo):
        if KIND == "transmission":
            return self.rpc("torrent-add", {"metainfo": base64.b64encode(metainfo).decode(), "download-dir": "/data/downloads/complete", "paused": False})["result"]
        edge, form = "probe-edge", b""
        for name, value in (("savepath", b"/data/downloads/complete"), ("seedMode", b"true")):
            form += b"--%s\r\nContent-Disposition: form-data; name=\"%s\"\r\n\r\n%s\r\n" % (edge.encode(), name.encode(), value)
        form += b"--%s\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"a.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n%s\r\n--%s--\r\n" % (edge.encode(), metainfo, edge.encode())
        return ask(f"http://127.0.0.1:{PORT}/api/v2/torrents/add", form, {"Content-Type": f"multipart/form-data; boundary={edge}"} | self.session)[:2]

    def held(self):
        if KIND == "transmission":
            got = self.rpc("torrent-get", {"fields": ["hashString", "percentDone", "labels", "downloadDir"]})
            return {t["hashString"]: (t["percentDone"], t["labels"], t["downloadDir"]) for t in got.get("arguments", {}).get("torrents", [])}
        code, body, _ = ask(f"http://127.0.0.1:{PORT}/api/v2/torrents/info", None, self.session)
        return {t["hash"]: (t["progress"], t["tags"], t["save_path"]) for t in json.loads(body)} if code == 200 else {}


client = Client()
print("client up", client.up())
print("held on one:", client.add(held[1]))
time.sleep(10)
print("before", client.held())
AS = ["sudo", "setpriv", "--reuid", "1000", "--regid", "1000", "--clear-groups"]
sudo("install", "-m", "755", ADAPTER, "/usr/local/bin/cross-seed-adapter")
adapter = subprocess.Popen([*AS, "/usr/local/bin/cross-seed-adapter", "--listen", "0.0.0.0:8080", "--upstream", str(ROOT / "xseed"), "--configuration", str(ROOT / "adapter")], stderr=open("/tmp/adapter.log", "w"))
for _ in range(30):
    if ask("http://127.0.0.1:8080/", None)[0] != 0:
        break
    time.sleep(1)
else:
    print("the adapter does not answer; it ended with", adapter.poll())
    sys.exit(open("/tmp/adapter.log").read()[-3000:] or "and said nothing")


def contract(operation, body):
    return ask(f"http://127.0.0.1:8080/lemonfiber/torrent.crossseed/v1/{operation}", json.dumps(body).encode(),
               {"Authorization": f"Bearer {KEY}", "Content-Type": "application/json"})[:2]


print("client handed", contract("use_client", {"given": {"dry_run": False, "host": "client", "port": PORT, "protocol": KIND, "credential": {"user-pass": {"username": "probe", "password": PW}}}}))
print("indexers handed", contract("use_indexers", {"given": {"dry_run": False, "indexers": [
    {"name": one, "url": f"http://127.0.0.1:{FEEDS}/{one}/api", "api_key": "x"} for one in ("one", "two")]}}))
if adapter.poll() is not None or not (ROOT / "adapter/given.json").exists():
    sys.exit("what was handed is not kept: " + open("/tmp/adapter.log").read()[-3000:])
told = subprocess.run(["sudo", "cat", str(ROOT / "xseed/lemonfiber.json")], capture_output=True, text=True).stdout
print("cross-seed holds the client's password:", PW in told, "; its client:", json.loads(told)["torrentClients"][0].split("@")[-1])
docker("run", "-d", "--name", "xseed", "--network", "host", "--user", "1000:1000", "-v", f"{ROOT}/xseed:/config", "-v", f"{ROOT}/data:/data", XSEED, "daemon")
for _ in range(60):
    if ask("http://127.0.0.1:2468/api/ping")[0] == 200:
        break
    time.sleep(2)
time.sleep(15)


def search():
    code = ask("http://127.0.0.1:2468/api/webhook", json.dumps({"infoHash": held[0], "ignoreCrossSeeds": False, "ignoreExcludeRecentSearch": True, "ignoreExcludeOlder": True}).encode(),
               {"X-Api-Key": APIKEY, "Content-Type": "application/json"})[:2]
    time.sleep(75)
    return code


def kept():
    return subprocess.run(["sudo", "ls", str(ROOT / "xseed/output")], capture_output=True, text=True).stdout.split("\n")[:-1]


ok = {}
print("search", search())
now = client.held()
print("after", now)
ok["the duplicate on one is refused"] = again[0] not in now
ok["the torrent on two is added"] = other[0] in now
ok["the file of the duplicate is gone"] = not any(again[0] in name for name in kept())
print("kept", kept())
print("== with the client off")
offered["two"] = third
docker("stop", "client")
print("search", search())
docker("start", "client")
print("client up", client.up())
time.sleep(8)
now = client.held()
print("after", now)
ok["nothing is added with the client off"] = third[0] not in now
print("== with the client on again, the third is no duplicate")
print("search", search())
now = client.held()
ok["what was not added is added once the client answers"] = third[0] in now
ok["the duplicate is refused still"] = again[0] not in now
print("== torrents added as cross-seed adds them, beside a film with extras and a season on one")
extra = os.urandom(3000)
films = [(f"film-{n}.mkv", os.urandom(1 << 20) * (20 + n)) for n in range(2)]
season = [(f"Show.S01E0{n}.mkv", os.urandom(1 << 20) * (10 + n)) for n in (1, 2, 3)]
for folder, files in (("Film.Pack", [films[0], ("extra.txt", extra)]), ("Show.S01", season)):
    subprocess.run([*AS, "mkdir", "-p", str(ROOT / "data/downloads/complete" / folder)], check=True)
    for name, body in files:
        (ROOT / "data/downloads/complete" / folder / name).write_bytes(body)
    sudo("chmod", "-R", "a+rwX", str(ROOT / "data"))
    print("held", folder, client.add(pack(folder, files, "one", folder)[1]))
time.sleep(20)
print("before", client.held())
entry = json.loads(told)["torrentClients"][0]
secret = entry.split("//")[1].split("@")[0].split(":")[1]


def through(metainfo):
    if KIND == "transmission":
        pair = base64.b64encode(f"cross-seed:{secret}".encode()).decode()
        return ask("http://127.0.0.1:8080/client/live/transmission/rpc", json.dumps({"method": "torrent-add", "arguments": {
            "metainfo": base64.b64encode(metainfo).decode(), "download-dir": "/data/downloads/cross-seed", "paused": True, "labels": ["cross-seed"]}}).encode(), {"Authorization": f"Basic {pair}"})[:2]
    edge = "probe-edge"
    form = b"--%s\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"a.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n%s\r\n" % (edge.encode(), metainfo)
    for name, value in (("savepath", b"/data/downloads/cross-seed"), ("tags", b"cross-seed"), ("stopped", b"true"), ("foo", b"bar")):
        form += b"--%s\r\nContent-Disposition: form-data; name=\"%s\"\r\n\r\n%s\r\n" % (edge.encode(), name.encode(), value)
    return ask("http://127.0.0.1:8080/client/live/qbittorrent/api/v2/torrents/add", form + b"--%s--\r\n" % edge.encode(),
               {"Content-Type": f"multipart/form-data; boundary={edge}", "Cookie": f"SID={secret}"})[:2]


for name, one, wanted in (
    ("one that differs by an extra text alone is refused", pack("Film.Again", [films[0], ("extra.txt", extra), ("note.txt", b"a note")], "one", "AGAIN"), False),
    ("another film with the same extras is added", pack("Film.Other", [films[1], ("extra.txt", extra)], "one", "OTHER"), True),
    ("a single episode of the season on one is refused", pack("Show.S01E02", [season[1]], "one", "EPISODE"), False),
    ("a single episode is added on another tracker", pack("Show.S01E02", [season[1]], "two", "EPISODE-2"), True),
):
    print(name, through(one[1]))
    time.sleep(4)
    ok[name] = (one[0] in client.held()) == wanted
for call in ("torrents/delete", "app/preferences"):
    code = ask(f"http://127.0.0.1:8080/client/live/qbittorrent/api/v2/{call}", b"hashes=all", {"Cookie": f"SID={secret}"})[0]
    ok[f"{call} does not get through"] = code == 404
ok["nothing gets through without the secret"] = ask("http://127.0.0.1:8080/client/live/qbittorrent/api/v2/app/version", b"")[0] == 403
print("== the contract's words"), print(contract("credentials", {})), print(contract("matches", {}))
print("adapter log"), print(open("/tmp/adapter.log").read()[-3000:])
print("cross-seed log"), print(docker("logs", "xseed").stdout[-7000:].replace(APIKEY, "<key>"))
for name, held_so in ok.items():
    print("OK " if held_so else "NOT", name)
sys.exit(0 if all(ok.values()) else 1)

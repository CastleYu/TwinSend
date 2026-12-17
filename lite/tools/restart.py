"""Exercise the production engine through two processes. No auto-accept engine option."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

DRIVER = Path(sys.argv[1]).resolve()
PORT = int(os.getenv("TWIN_TEST_PORT","49741"))
def digest(p):
    with p.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()
class Node:
    def __init__(self, root, i):
        self.p = subprocess.Popen([str(DRIVER)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                                  text=True, encoding="utf-8",bufsize=1)
        self.dir=root/str(i)
        self.call("init", data=str(self.dir/"db"),inbox=str(self.dir/"inbox"),
                  alias="Twin test "+str(i), bi=PORT+i,ls=PORT+2+i)
    def call(self, op="state", **kwargs):
        self.p.stdin.write(json.dumps(dict(op=op,**kwargs))+"\n")
        self.p.stdin.flush()
        data=json.loads(self.p.stdout.readline())
        if "error" in data: raise RuntimeError(data["error"])
        return data
    def stop(self):
        self.p.kill()
        self.p.wait(timeout=10)
    def wait(self, condition, timeout=40):
        start=time.monotonic()
        while time.monotonic()-start<timeout:
            s=self.call()
            for j in s["jobs"]:
                if condition(j):return j
            time.sleep(.012)
        raise TimeoutError(s)
    def accept(self):
        req=self.wait(lambda j:j["state"]=="pending")
        self.call("accept",id=req["id"])
        return req

def exercise(root):
    def pair():
        a,b=Node(root,0),Node(root,1)
        time.sleep(1)
        print("Listening",a.call()["warnings"],b.call()["warnings"],flush=True)
        return a,b
    src=root/"restart 测试.bin"
    with src.open("wb") as f:
        for i in range(128): f.write(os.urandom(1024*1024))
    expected=digest(src)
    a,b=pair()
    try:
        jid=a.call("send",protocol="bi",addr=f"127.0.0.1:{PORT+1}",path=str(src))["id"]
        req=b.accept()
        progress=b.wait(lambda j:j["done"]>=8*1024**2)
        assert progress["done"]<progress["size"], progress
        b.stop();a.stop()
        print("Killed both at",progress["done"],flush=True)
        a,b=pair()
        assert a.call()["jobs"][0]["state"]=="paused"
        a.call("retry",id=jid)
        assert b.accept()["id"]==req["id"]
        sent=a.wait(lambda j:j["state"]=="done")
        got=b.wait(lambda j:j["state"]=="done")
        assert 0<sent["resumed"]==got["resumed"]<src.stat().st_size,(sent,got)
        assert digest(Path(got["path"]))==expected
        print("Verified resumed",got["resumed"],"of",got["size"],expected,flush=True)
        for protocol in ("bi","ls"):
            port=PORT+(1 if protocol=="bi" else 3)
            start=time.monotonic()
            key=a.call("send",protocol=protocol,addr=f"127.0.0.1:{port}",path=str(src))["id"]
            req=b.accept()
            a.wait(lambda j:j["id"]==key and j["state"]=="done")
            got=b.wait(lambda j:j["id"]==req["id"] and j["state"]=="done")
            elapsed=time.monotonic()-start
            assert Path(got["path"]).name!=src.name and digest(Path(got["path"]))==expected
            print("Full transfer",protocol,round(elapsed,3),"s",round(128/elapsed,2),"MiB/s",flush=True)
        assert digest(b.dir/"inbox"/src.name)==expected
        print("PASS restart, content, no overwrite, encrypted BIShare + LocalSend HTTPS",flush=True)
    finally:
        a.stop();b.stop()

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="twinsend-") as directory:
        exercise(Path(directory))

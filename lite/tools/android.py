"""Windows host build, with no Gradle or Flutter runtime."""
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import zipfile

root=Path(__file__).resolve().parents[1]
src=root/"android"
out=root/"build"/"android"
sdk=Path(os.environ["ANDROID_HOME"])
jdk=Path(os.environ["JAVA_HOME"])/"bin"
os.environ["PATH"]=str(jdk)+os.pathsep+os.environ["PATH"]
bt=sdk/"build-tools"/os.getenv("ANDROID_BUILD_TOOLS","35.0.1")
jar=sdk/"platforms"/"android-35"/"android.jar"
ndk=sdk/"ndk"/os.getenv("ANDROID_NDK_VERSION","25.1.8937393")/"toolchains"/"llvm"/"prebuilt"/"windows-x86_64"/"bin"
target_dir=Path(os.getenv("CARGO_TARGET_DIR",root/"engine"/"target"))
def run(*args):
    print(Path(args[0]).name,flush=True)
    subprocess.run([str(x) for x in args],check=True)

for arch,abi in (("aarch64","arm64-v8a"),("x86_64","x86_64")):
    target=f"{arch}-linux-android"
    key=target.replace("-","_")
    lib=out/"lib"/abi
    lib.mkdir(parents=True,exist_ok=True)
    if "--skip-engine" not in sys.argv:
        os.environ["CC_"+key]=str(ndk/f"{target}26-clang.cmd")
        os.environ["AR_"+key]=str(ndk/"llvm-ar.exe")
        os.environ[f"CARGO_TARGET_{key.upper()}_LINKER"]=str(ndk/"clang.exe")
        os.environ[f"CARGO_TARGET_{key.upper()}_RUSTFLAGS"]=f"-C link-arg=--target={target}26 -C link-arg=-Wl,-z,max-page-size=16384"
        run("cargo","build","--manifest-path",root/"engine"/"Cargo.toml","--locked","--release","--lib","--target",target)
    shutil.copy2(target_dir/target/"release"/"libtwinsend.so",lib)
    run(ndk/"clang.exe",f"--target={target}26","-Os","-shared","-fPIC","-Wl,-z,max-page-size=16384",f"-L{lib}",src/"bridge.c","-ltwinsend","-o",lib/"libbridge.so")
    run(ndk/"llvm-strip.exe","--strip-unneeded",lib/"libtwinsend.so",lib/"libbridge.so")
classes=out/"classes"
dex=out/"dex"
classes.mkdir(exist_ok=True)
dex.mkdir(exist_ok=True)
run(jdk/"javac.exe","-encoding","UTF-8","--release","8","-classpath",jar,"-d",classes,src/"MainActivity.java")
run(jdk/"jar.exe","cf",out/"classes.jar","-C",classes,".")
run(bt/"d8.bat","--lib",jar,"--min-api","26","--output",dex,out/"classes.jar")
run(bt/"aapt2.exe","link","-I",jar,"--manifest",src/"AndroidManifest.xml","-o",out/"unsigned.apk")
with zipfile.ZipFile(out/"unsigned.apk","a",zipfile.ZIP_DEFLATED) as z:
    z.write(dex/"classes.dex","classes.dex")
    for f in (out/"lib").glob("*/*.so"):z.write(f,f.relative_to(out).as_posix())
    for n in ("LICENSE","NOTICE"):z.write(root.parent/n,"assets/"+n)
run(bt/"zipalign.exe","-f","-p","4",out/"unsigned.apk",out/"aligned.apk")
keys=Path(os.getenv("TWINSEND_KEYS",Path.home()/".android"/"twinsend"))
keys.mkdir(parents=True,exist_ok=True)
key=keys/"prototype.p12"
password=keys/"prototype.pass"
var="TWINSEND_BUILD_PASSWORD"
if not key.exists():
    os.environ[var]=secrets.token_hex(32)
    password.write_text(os.environ[var],encoding="ascii")
    run(jdk/"keytool.exe","-genkeypair","-keystore",key,"-storetype","PKCS12","-alias","prototype","-keyalg","RSA","-keysize","3072","-validity","3650","-storepass:env",var,"-dname","CN=TwinSend local prototype")
os.environ[var]=password.read_text(encoding="ascii").strip()
apk=out.parent/"TwinSend-android.apk"
run(bt/"apksigner.bat","sign","--ks",key,"--ks-pass","env:"+var,"--out",apk,out/"aligned.apk")
run(bt/"apksigner.bat","verify",apk)
print(apk,apk.stat().st_size)

"""Makes dist/TIDE-<version>-setup.exe.

    python setup/build.py [--exe target/release/tide.exe] [--float FLOAT-setup.exe]
                          [--sign THUMBPRINT | --sign certificate.pfx]

With --sign, TIDE, its uninstaller, FLOAT's setup and the setup itself are
signed and stamped with the time, and nothing is made if one of them can't be.
The thumbprint is that of a certificate in Windows' own store.

Build TIDE first (cargo build --release), and the icon's pictures
(cargo test pictures_of_the_icon -- --ignored; python setup/icon.py)."""
import argparse, glob, os, re, shutil, subprocess, sys

from PIL import Image

here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(here, "setup"))
from icon import picture

a = argparse.ArgumentParser()
a.add_argument("--exe", default=os.path.join(here, "target", "release", "tide.exe"))
a.add_argument("--float", default="")
a.add_argument("--sign", default="")
o = a.parse_args()

version = re.search(r'^version = "([\d.]+)"', open(f"{here}/Cargo.toml", encoding="utf8").read(), re.M)[1]
float_setup = o.float or max(glob.glob(os.path.join(here, "..", "FLOAT", "src-tauri", "target", "release", "bundle", "nsis", "FLOAT_*-setup.exe")), key=os.path.getmtime)
float_version = re.search(r"FLOAT_([\d.]+)_", os.path.basename(float_setup))[1]

# The picture: the icon's sky and sea, cut to the setup's tall strip, big
# enough for sharp screens.
art = os.path.join(here, "target", "setup")
os.makedirs(art, exist_ok=True)
big = picture(1024)
edge = 32
tile = big.crop((edge, edge, 1024 - edge, 1024 - edge))
h, w = 772, 354
tile = tile.resize((h, h), Image.LANCZOS)
tile.crop(((h - w) // 2, 0, (h - w) // 2 + w, h)).convert("RGB").save(f"{art}/side.bmp")



def signer():
    """The signing command, up to the files."""
    kits = glob.glob(r"C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\signtool.exe")
    tool = shutil.which("signtool") or (max(kits) if kits else sys.exit("--sign needs signtool, from the Windows SDK"))
    if os.path.isfile(o.sign):
        by = ["/f", os.path.abspath(o.sign)]
    else:
        by = ["/sha1", re.sub(r"[^0-9A-Fa-f]", "", o.sign)]
        if len(by[1]) != 40:
            sys.exit("--sign takes a certificate's thumbprint (40 letters and digits) or a .pfx file")
    return [tool, "sign", "/q", *by, "/fd", "SHA256", "/tr", "http://time.certum.pl", "/td", "SHA256", "/d", "TIDE"]


exe, float_setup = os.path.abspath(o.exe), os.path.abspath(float_setup)
extra = []
if o.sign:
    sign = signer()
    # Copies are signed: what was built stays as it was.
    exe, float_setup = shutil.copy(exe, f"{art}/tide.exe"), shutil.copy(float_setup, f"{art}/float-setup.exe")
    subprocess.run([*sign, exe, float_setup], check=True)
    extra = ["/DSIGN=" + subprocess.list2cmdline(sign)]

makensis = shutil.which("makensis") or os.path.join(os.environ["LOCALAPPDATA"], "tauri", "NSIS", "makensis.exe")
os.makedirs(f"{here}/dist", exist_ok=True)
out = os.path.join(here, "dist", f"TIDE-{version}-setup.exe")
names = dict(VERSION=version, EXE=os.path.abspath(exe), FLOAT=os.path.abspath(float_setup), FLOAT_VERSION=float_version, ART=art, OUT=out)
r = subprocess.run([makensis, "/V2", "/WX", *[f"/D{k}={v}" for k, v in names.items()], *extra, os.path.join(here, "setup", "tide.nsi")])
if r.returncode:
    sys.exit(r.returncode)
if o.sign:
    try:
        subprocess.run([*sign, out], check=True)
    except subprocess.CalledProcessError:
        os.remove(out)
        sys.exit("the setup couldn't be signed")
print(out, f"{os.path.getsize(out) / 1e6:.1f} MB, with FLOAT {float_version},", "signed" if o.sign else "not signed")

#!/usr/bin/env python3
"""Puts the Android APK's SHA-256 and size into the update manifest and signs it again.

`nsh update-manifest` takes only the desktop archives: for Android it writes
the link `--link android=<url>` names, which apps open in the browser. With
the APK's hash and size under the manifest's signature, the app downloads the
APK, checks it and asks to install it itself (src/platform/android/updates.rs).

    sign-android-update.py <directory of latest.json> <the APK> <update.secret>

Rewrites latest.json and latest.json.sig in that directory, and stops if the
secret is not the key the apps trust (nsh.json's updater.publicKey). Needs the
`cryptography` package (pip install cryptography).
"""

import base64
import hashlib
import json
import sys
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

# What nsh's updater (nsh-updater's `CONTEXT`) signs and checks before the
# manifest's bytes.
CONTEXT = b"nsh-updater-manifest\0"


def main(directory: str, apk: str, secret: str) -> None:
    manifest_file = Path(directory) / "latest.json"
    manifest = json.loads(manifest_file.read_bytes())
    android = manifest.get("platforms", {}).get("android")
    if android is None:
        sys.exit(f"{manifest_file} has no android entry: pass --link android=<url> to nsh update-manifest")

    digest = hashlib.sha256()
    size = 0
    with open(apk, "rb") as file:
        while chunk := file.read(1 << 20):
            digest.update(chunk)
            size += len(chunk)
    android["sha256"] = digest.hexdigest()
    android["size"] = size

    data = json.dumps(manifest, indent=2, ensure_ascii=False).encode()
    seed = base64.b64decode(Path(secret).read_text().strip())
    key = Ed25519PrivateKey.from_private_bytes(seed)
    config = json.loads((Path(__file__).parent.parent / "nsh.json").read_bytes())
    if key.public_key().public_bytes_raw() != base64.b64decode(config["updater"]["publicKey"]):
        sys.exit(f"{secret} is not the key of nsh.json's updater.publicKey: no app would take the update")
    signature = key.sign(CONTEXT + data)
    manifest_file.write_bytes(data)
    (Path(directory) / "latest.json.sig").write_text(base64.b64encode(signature).decode())
    print(f"android: {size} bytes, SHA-256 {android['sha256']}; {manifest_file} signed again")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(*sys.argv[1:])

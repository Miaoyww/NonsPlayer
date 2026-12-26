"""Generate a Tauri updater feed from collected, signed installers."""
import argparse
import base64
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
from urllib.parse import quote


def read_signature(path):
    signature = path.read_text(encoding="utf-8").strip()
    decoded = base64.b64decode(signature, validate=True)
    if not decoded.startswith(b"untrusted comment:"):
        raise ValueError("Invalid Tauri updater signature")
    return signature


def manifest(
    tag,
    assets,
    notes,
    base_url,
    pub_date=None,
    linux_assets=None,
    android_assets=None,
    windows_arm64_assets=None,
    linux_arm64_assets=None,
):
    if not re.fullmatch(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", tag):
        raise ValueError("Expected stable release tag v<major>.<minor>.<patch>")
    if not base_url.startswith("https://"):
        raise ValueError("Updater assets require HTTPS")
    installers = sorted(assets.glob(f"Nons_{tag[1:]}_*-setup.exe"))
    if len(installers) != 1:
        raise ValueError("Expected one NSIS installer for the release version")
    installer = installers[0]
    signature = read_signature(installer.with_name(installer.name + ".sig"))
    platforms = {
        "windows-x86_64": {
            "url": f"{base_url.rstrip('/')}/{quote(installer.name)}",
            "signature": signature,
        }
    }
    if windows_arm64_assets is not None:
        installers = sorted(windows_arm64_assets.glob(f"Nons_{tag[1:]}_arm64-setup.exe"))
        if len(installers) != 1:
            raise ValueError("Expected one Windows ARM64 NSIS installer for the release version")
        installer = installers[0]
        windows_arm64_signature = read_signature(installer.with_name(installer.name + ".sig"))
        platforms["windows-aarch64"] = {
            "url": f"{base_url.rstrip('/')}/{quote(installer.name)}",
            "signature": windows_arm64_signature,
        }
    if linux_assets is not None:
        appimage = linux_assets / f"Nons_{tag[1:]}_amd64.AppImage"
        if not appimage.is_file():
            raise ValueError(f"Missing Linux AppImage: {appimage.name}")
        linux_signature = read_signature(appimage.with_name(appimage.name + ".sig"))
        platforms["linux-x86_64-appimage"] = {
            "url": f"{base_url.rstrip('/')}/{quote(appimage.name)}",
            "signature": linux_signature,
        }
    if linux_arm64_assets is not None:
        appimage = linux_arm64_assets / f"Nons_{tag[1:]}_aarch64.AppImage"
        if not appimage.is_file():
            raise ValueError(f"Missing Linux ARM64 AppImage: {appimage.name}")
        linux_arm64_signature = read_signature(appimage.with_name(appimage.name + ".sig"))
        platforms["linux-aarch64-appimage"] = {
            "url": f"{base_url.rstrip('/')}/{quote(appimage.name)}",
            "signature": linux_arm64_signature,
        }
    if android_assets is not None:
        apk = android_assets / f"Nons-{tag[1:]}-android-arm64-release.apk"
        if not apk.is_file():
            raise ValueError(f"Missing Android APK: {apk.name}")
        android_signature = read_signature(apk.with_name(apk.name + ".sig"))
        platforms["android-aarch64"] = {
            "url": f"{base_url.rstrip('/')}/{quote(apk.name)}",
            "signature": android_signature,
        }
    return {
        "version": tag[1:],
        "notes": notes,
        "pub_date": pub_date or datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
        "platforms": platforms,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("assets", type=Path)
    parser.add_argument("notes", type=Path)
    parser.add_argument("--base-url", required=True)
    parser.add_argument("--linux-assets", type=Path)
    parser.add_argument("--android-assets", type=Path)
    parser.add_argument("--windows-arm64-assets", type=Path)
    parser.add_argument("--linux-arm64-assets", type=Path)
    parser.add_argument("--pub-date")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--checksum", action="store_true")
    args = parser.parse_args()
    output = args.output or args.assets / "latest.json"
    # Both feeds retain identical versions, notes, signatures and publication dates.
    existing = args.assets / "latest.json"
    pub_date = args.pub_date
    if pub_date is None and existing.exists():
        pub_date = json.loads(existing.read_text(encoding="utf-8"))["pub_date"]
    value = manifest(
        args.tag,
        args.assets,
        args.notes.read_text(encoding="utf-8"),
        args.base_url,
        pub_date,
        args.linux_assets,
        args.android_assets,
        args.windows_arm64_assets,
        args.linux_arm64_assets,
    )
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if args.checksum:
        checksum = args.assets / "SHA256SUMS.txt"
        lines = [line for line in checksum.read_text(encoding="utf-8").splitlines() if not line.endswith(f"  {output.name}")]
        lines.append(f"{hashlib.sha256(output.read_bytes()).hexdigest()}  {output.name}")
        checksum.write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()

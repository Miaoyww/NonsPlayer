"""Validate release metadata and collect Nons desktop and Android release assets."""
import argparse
import glob
import hashlib
import json
from pathlib import Path
import re
import shutil
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


WINDOWS_ARCHES = ("x64", "arm64")
LINUX_ARCH_PACKAGES = {
    "x64": {"appimage": "amd64", "deb": "amd64"},
    "arm64": {"appimage": "aarch64", "deb": "arm64"},
}


def validate_arch(arch):
    if arch not in WINDOWS_ARCHES:
        raise ValueError(f"Unsupported architecture: {arch}")
    return arch


def target_release_dir(native, target=None):
    directory = native / "target"
    if target:
        directory = directory / target
    return directory / "release"


def validate_version(root, tag):
    if not re.fullmatch(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", tag):
        raise ValueError("Release tag must be v<major>.<minor>.<patch>, for example v1.0.0")
    version = tag[1:]
    native = root / "app/src-tauri"
    cargo = tomllib.loads((native / "Cargo.toml").read_text(encoding="utf-8"))
    lock = tomllib.loads((native / "Cargo.lock").read_text(encoding="utf-8"))
    locked = next(p["version"] for p in lock["package"] if p["name"] == cargo["package"]["name"])
    versions = {
        "app/package.json": read_json(root / "app/package.json")["version"],
        "tauri.conf.json": read_json(native / "tauri.conf.json")["version"],
        "Cargo.toml": cargo["package"]["version"],
        "Cargo.lock": locked,
    }
    for name, actual in versions.items():
        if actual != version:
            raise ValueError(f"{name} has version {actual}; tag requires {version}")
    return version


def release_notes(root, tag):
    version = validate_version(root, tag)
    changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8-sig")
    sections = re.split(r"^## ", changelog, flags=re.MULTILINE)
    for section in sections[1:]:
        heading, _, body = section.partition("\n")
        if re.fullmatch(rf"\[{re.escape(version)}\](?: - \d{{4}}-\d{{2}}-\d{{2}})?\s*", heading):
            if body.strip():
                return body.strip() + "\n"
            break
    raise ValueError(f"No release notes found in CHANGELOG.md for [{version}]")


def portable_name(root, version, arch="x64"):
    product = read_json(root / "app/src-tauri/tauri.conf.json")["productName"]
    return f"{product}_{version}_windows_{validate_arch(arch)}_portable"


def portable_resources(native, configs):
    """Return Tauri bundle resources as portable archive paths and source files."""
    mappings = {}
    lists = []
    for config in configs:
        resources = config.get("bundle", {}).get("resources", [])
        if isinstance(resources, dict):
            mappings.update(resources)
        elif isinstance(resources, list):
            lists.extend(resource for resource in resources if resource not in lists)
        else:
            raise ValueError("Tauri bundle.resources must be a mapping or list")

    files = {}

    def add_file(relative, path):
        previous = files.get(relative)
        if previous is not None and previous.resolve() != path.resolve():
            raise ValueError(f"Duplicate portable resource path: {relative}")
        files[relative] = path

    for pattern, destination in mappings.items():
        source = Path(pattern)
        resolved = source if source.is_absolute() else native / source
        matches = [Path(path) for path in glob.glob(str(resolved), recursive=True)]
        if not matches:
            raise ValueError(f"Missing portable resource: {resolved}")
        has_glob = glob.has_magic(pattern)
        for match in matches:
            if match.is_dir():
                for path in sorted(match.rglob("*")):
                    if path.is_file() and path.name != ".gitkeep":
                        relative = Path(destination) / path.relative_to(match)
                        add_file(relative.as_posix(), path)
            elif match.is_file() and match.name != ".gitkeep":
                relative = (
                    Path(destination) / match.name
                    if has_glob or str(destination).endswith(("/", "\\"))
                    else Path(destination)
                )
                add_file(relative.as_posix(), match)

    for pattern in lists:
        source = Path(pattern)
        resolved = source if source.is_absolute() else native / source
        matches = [Path(path) for path in glob.glob(str(resolved), recursive=True)]
        if not matches:
            raise ValueError(f"Missing portable resource: {resolved}")
        for match in matches:
            paths = match.rglob("*") if match.is_dir() else [match]
            for path in sorted(paths):
                if not path.is_file() or path.name == ".gitkeep":
                    continue
                relative = path.relative_to(native).as_posix()
                add_file(relative, path)
    return files


def build_portable(root, tag, output, target=None, arch="x64"):
    validate_arch(arch)
    version = validate_version(root, tag)
    native = root / "app/src-tauri"
    config = read_json(native / "tauri.conf.json")
    windows = read_json(native / "tauri.windows.conf.json")
    name = portable_name(root, version, arch)
    executable = target_release_dir(native, target) / f"{config['mainBinaryName']}.exe"
    symbols = executable.with_suffix(".pdb")
    if not executable.is_file():
        raise ValueError(f"Missing portable executable: {executable}")
    if not symbols.is_file() or not symbols.stat().st_size:
        raise ValueError(f"Missing portable debug symbols: {symbols}")
    files = {executable.name: executable, symbols.name: symbols}
    # Use the same resource declarations as the Windows installers, never the entire target directory.
    for relative, path in portable_resources(native, [config, windows]).items():
        if Path(relative).is_absolute() or ".." in Path(relative).parts or relative in files:
            raise ValueError(f"Invalid or duplicate portable resource path: {relative}")
        files[relative] = path
    output.mkdir(parents=True, exist_ok=True)
    archive_path = output / f"{name}.zip"
    arch_label = "ARM64" if arch == "arm64" else "x64"
    readme = (
        f"Nons {version} Windows {arch_label} 免安装版\n\n"
        f"请完整解压整个目录，再运行 {executable.name}；不要在压缩包内直接启动或单独移动 EXE。\n"
        "需要 Microsoft Edge WebView2 Runtime；缺失时请先从微软官方网站安装：\n"
        "https://developer.microsoft.com/microsoft-edge/webview2/\n\n"
        "插件和适配器由商店安装，音频播放使用系统 WebView。\n"
        f"请保留 {symbols.name}，用于错误日志中的函数名和代码行号。\n"
        "设置、账号、曲库、插件、缓存和 WebView 数据保存到程序目录的 data 文件夹，与安装版独立。\n\n"
        "请放在可写目录并保留 portable.flag；移动整个目录可携带数据，旧用户数据不会自动迁移。\n"
        "账号与插件凭据以文件保存于 data/credentials，请妥善保管整个目录。\n"
    )
    with zipfile.ZipFile(archive_path, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        for relative, source in sorted(files.items()):
            archive.write(source, f"{name}/{relative}")
        archive.writestr(f"{name}/portable.flag", "")
        archive.writestr(f"{name}/README.txt", readme)
    print(f"Portable: {archive_path}")
    return archive_path


def collect_files(root, tag, output, target=None, arch="x64"):
    validate_arch(arch)
    version = validate_version(root, tag)
    native = root / "app/src-tauri"
    config = read_json(native / "tauri.conf.json")
    product = config["productName"]
    bundle = target_release_dir(native, target) / "bundle"
    sources = []
    for directory, suffix in [("msi", ".msi"), ("nsis", ".exe")]:
        matches = sorted((bundle / directory).glob(f"{product}_{version}_*{suffix}"))
        if len(matches) != 1:
            raise ValueError(f"Expected one {directory} installer for {version}, found {len(matches)}")
        sources.append((matches[0], matches[0].name))
        if config["bundle"].get("createUpdaterArtifacts"):
            signature = matches[0].with_name(matches[0].name + ".sig")
            if not signature.is_file() or not signature.read_text(encoding="utf-8").strip():
                raise ValueError(f"Missing updater signature: {signature}")
            sources.append((signature, signature.name))
    portable = bundle / "portable" / f"{portable_name(root, version, arch)}.zip"
    if not portable.is_file():
        raise ValueError(f"Missing portable archive: {portable}")
    sources.append((portable, portable.name))
    write_assets(output, sources, "SHA256SUMS.txt" if arch == "x64" else f"SHA256SUMS-windows-{arch}.txt")


def collect_android_files(root, tag, output):
    version = validate_version(root, tag)
    config = read_json(root / "app/src-tauri/tauri.conf.json")
    android_dir = root / ".local/android"
    candidates = [
        android_dir / f"Nons-{version}-android-arm64-release.apk",
        android_dir / f"Nons-{version}-android-arm64-debug.apk",
    ]
    apk = next((candidate for candidate in candidates if candidate.is_file()), candidates[-1])
    checksum = apk.with_suffix(".apk.sha256")
    if not apk.is_file() or not checksum.is_file():
        raise ValueError(f"Missing verified Android APK or checksum: {apk}")
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if checksum.read_text(encoding="ascii").strip() != f"{digest}  {apk.name}":
        raise ValueError("Android APK checksum does not match the verified build")
    sources = [(apk, apk.name)]
    if config["bundle"].get("createUpdaterArtifacts"):
        signature = apk.with_name(apk.name + ".sig")
        if not signature.is_file() or not signature.read_text(encoding="utf-8").strip():
            raise ValueError(f"Missing updater signature: {signature}")
        sources.append((signature, signature.name))
    write_assets(output, sources, "SHA256SUMS-android.txt")


def collect_linux_files(root, tag, output, target=None, arch="x64"):
    if arch not in LINUX_ARCH_PACKAGES:
        raise ValueError(f"Unsupported architecture: {arch}")
    version = validate_version(root, tag)
    native = root / "app/src-tauri"
    product = read_json(native / "tauri.conf.json")["productName"]
    bundle = target_release_dir(native, target) / "bundle"
    packages = LINUX_ARCH_PACKAGES[arch]
    sources = []
    for directory, suffix, label, package_arch in [
        ("appimage", ".AppImage", "appimage", packages["appimage"]),
        ("appimage", ".AppImage.sig", "appimage signature", packages["appimage"]),
        ("deb", ".deb", "deb package", packages["deb"]),
    ]:
        matches = sorted((bundle / directory).glob(f"{product}_{version}_{package_arch}{suffix}"))
        if len(matches) != 1:
            raise ValueError(f"Expected one {label} for {version} ({arch}), found {len(matches)}")
        if suffix == ".AppImage.sig" and not matches[0].read_text(encoding="utf-8").strip():
            raise ValueError(f"Empty appimage signature for {version}")
        sources.append((matches[0], matches[0].name))
    write_assets(output, sources, "SHA256SUMS-linux.txt" if arch == "x64" else f"SHA256SUMS-linux-{arch}.txt")


def collect_mac_files(root, tag, output, target=None):
    version = validate_version(root, tag)
    native = root / "app/src-tauri"
    config = read_json(native / "tauri.conf.json")
    product = config["productName"]
    bundle = target_release_dir(native, target) / "bundle"
    matches = sorted((bundle / "dmg").glob(f"{product}_{version}_*.dmg"))
    if len(matches) != 1:
        raise ValueError(f"Expected one macOS dmg for {version}, found {len(matches)}")
    dmg = matches[0]
    arch = dmg.stem.rsplit("_", 1)[-1]
    sources = [(dmg, dmg.name)]
    if config["bundle"].get("createUpdaterArtifacts"):
        archive = bundle / "macos" / f"{product}.app.tar.gz"
        if not archive.is_file():
            raise ValueError(f"Missing macOS updater bundle: {archive}")
        signature = archive.with_name(archive.name + ".sig")
        if not signature.is_file() or not signature.read_text(encoding="utf-8").strip():
            raise ValueError(f"Missing updater signature: {signature}")
        archive_name = f"{product}_{version}_{arch}.app.tar.gz"
        sources.extend([(archive, archive_name), (signature, f"{archive_name}.sig")])
    write_assets(output, sources, f"SHA256SUMS-mac-{arch}.txt")


def write_assets(output, sources, checksum_name="SHA256SUMS.txt"):
    if output.exists() and any(output.iterdir()):
        raise ValueError(f"Release output must be empty: {output}")
    output.mkdir(parents=True, exist_ok=True)
    checksums = []
    for source, name in sources:
        target = output / name
        shutil.copy2(source, target)
        with target.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        checksums.append(f"{digest}  {name}\n")
        print(f"Collect: {name}")
    (output / checksum_name).write_text("".join(checksums), encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "command",
        choices=["notes", "portable", "files", "android-files", "linux-files", "mac-files"],
    )
    parser.add_argument("tag")
    parser.add_argument("output", type=Path)
    parser.add_argument("--target")
    parser.add_argument("--arch", choices=WINDOWS_ARCHES, default="x64")
    args = parser.parse_args()
    if args.command == "notes":
        notes = release_notes(ROOT, args.tag)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(notes, encoding="utf-8")
        print(f"Release notes: {args.output}")
    elif args.command == "portable":
        build_portable(ROOT, args.tag, args.output, args.target, args.arch)
    elif args.command == "android-files":
        collect_android_files(ROOT, args.tag, args.output)
    elif args.command == "linux-files":
        collect_linux_files(ROOT, args.tag, args.output, args.target, args.arch)
    elif args.command == "mac-files":
        collect_mac_files(ROOT, args.tag, args.output, args.target)
    else:
        collect_files(ROOT, args.tag, args.output, args.target, args.arch)


if __name__ == "__main__":
    main()

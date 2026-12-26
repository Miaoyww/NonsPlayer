import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location("release", Path(__file__).resolve().parents[1] / "release.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.native = self.root / "app/src-tauri"
        self.native.mkdir(parents=True)
        self.write_json(self.root / "app/package.json", {"version": "1.0.0"})
        self.write_json(self.native / "tauri.conf.json", {
            "version": "1.0.0", "productName": "Nons", "mainBinaryName": "Nons",
            "bundle": {"resources": {}},
        })
        self.write_json(self.native / "tauri.windows.conf.json", {
            "bundle": {"resources": {}},
        })
        (self.native / "Cargo.toml").write_text('[package]\nname = "nons"\nversion = "1.0.0"\n')
        (self.native / "Cargo.lock").write_text('[[package]]\nname = "nons"\nversion = "1.0.0"\n')
        (self.root / "CHANGELOG.md").write_text(
            '# Changelog\n\n## [Unreleased]\n\nFuture changes\n\n## [1.0.0]\n\n### Added\n\n- First release\n\n## [0.1.0]\n\nOld release\n'
        )
        self.output = self.root / "release-files"

    def write_json(self, path, value):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value), encoding="utf-8")

    def assets(self):
        for directory, name in [("msi", "Nons_1.0.0_x64_zh-CN.msi"), ("nsis", "Nons_1.0.0_x64-setup.exe")]:
            folder = self.native / "target/release/bundle" / directory
            folder.mkdir(parents=True)
            (folder / name).write_bytes(b"installer fixture")
            (folder / name.replace("1.0.0", "0.1.0")).write_bytes(b"stale installer")
        executable = self.native / "target/release/Nons.exe"
        executable.write_bytes(b"executable fixture")
        executable.with_suffix(".pdb").write_bytes(b"debug symbols")
        folder = self.native / "bundled-plugins"
        folder.mkdir()
        (folder / ".gitkeep").touch()
        return release.build_portable(self.root, "v1.0.0", self.native / "target/release/bundle/portable")

    def test_portable_contains_only_executable_mapped_resources_and_instructions(self):
        portable = self.assets()
        with zipfile.ZipFile(portable) as archive:
            prefix = "Nons_1.0.0_windows_x64_portable/"
            names = archive.namelist()
            for relative in ["Nons.exe", "Nons.pdb", "README.txt", "portable.flag"]:
                self.assertIn(prefix + relative, names)
            self.assertFalse(any(name.endswith((".msi", ".gitkeep")) for name in names))
            self.assertEqual(archive.read(prefix + "Nons.pdb"), b"debug symbols")
            self.assertIn("WebView2", archive.read(prefix + "README.txt").decode())
            self.assertIn("data 文件夹", archive.read(prefix + "README.txt").decode())
            self.assertEqual(archive.read(prefix + "portable.flag"), b"")
            extracted = self.root / "extracted"
            archive.extractall(extracted)
            self.assertEqual((extracted / prefix / "Nons.exe").read_bytes(), b"executable fixture")

    def test_portable_supports_list_resources_and_deduplicates_platform_overrides(self):
        self.write_json(
            self.native / "tauri.conf.json",
            {
                "version": "1.0.0",
                "productName": "Nons",
                "mainBinaryName": "Nons",
                "bundle": {"resources": ["icons/taskbar/*.ico"]},
            },
        )
        self.write_json(
            self.native / "tauri.windows.conf.json",
            {"bundle": {"resources": ["icons/taskbar/*.ico"]}},
        )
        folder = self.native / "icons/taskbar"
        folder.mkdir(parents=True)
        (folder / "previous.ico").write_bytes(b"previous")
        (folder / "next.ico").write_bytes(b"next")

        portable = self.assets()
        with zipfile.ZipFile(portable) as archive:
            prefix = "Nons_1.0.0_windows_x64_portable/"
            self.assertEqual(archive.read(prefix + "icons/taskbar/previous.ico"), b"previous")
            self.assertEqual(archive.read(prefix + "icons/taskbar/next.ico"), b"next")

    def test_missing_portable_blocks_release_collection(self):
        portable = self.assets()
        portable.unlink()
        with self.assertRaisesRegex(ValueError, "Missing portable archive"):
            release.collect_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_portable_preserves_mapped_directories_and_individual_files(self):
        self.write_json(self.native / "tauri.windows.conf.json", {
            "bundle": {"resources": {"resources/": "data/", "license.txt": "LICENSE.txt"}},
        })
        folder = self.native / "resources/nested"
        folder.mkdir(parents=True)
        (folder / "settings.json").write_bytes(b"{}")
        (self.native / "license.txt").write_bytes(b"license")

        with zipfile.ZipFile(self.assets()) as archive:
            prefix = "Nons_1.0.0_windows_x64_portable/"
            self.assertEqual(archive.read(prefix + "data/nested/settings.json"), b"{}")
            self.assertEqual(archive.read(prefix + "LICENSE.txt"), b"license")

    def test_portable_rejects_conflicting_mapped_files(self):
        self.write_json(self.native / "tauri.windows.conf.json", {
            "bundle": {"resources": {"first.txt": "same.txt", "second.txt": "same.txt"}},
        })
        (self.native / "first.txt").write_bytes(b"first")
        (self.native / "second.txt").write_bytes(b"second")

        with self.assertRaisesRegex(ValueError, "Duplicate portable resource path"):
            self.assets()

    def test_portable_missing_executable_fails(self):
        portable = self.assets()
        portable.unlink()
        (self.native / "target/release/Nons.exe").unlink()
        with self.assertRaisesRegex(ValueError, "Missing portable executable"):
            release.build_portable(self.root, "v1.0.0", portable.parent)
        self.assertFalse(portable.exists())

    def test_portable_missing_or_empty_symbols_fail_before_writing_archive(self):
        portable = self.assets()
        portable.unlink()
        symbols = self.native / "target/release/Nons.pdb"
        symbols.unlink()
        with self.assertRaisesRegex(ValueError, "Missing portable debug symbols"):
            release.build_portable(self.root, "v1.0.0", portable.parent)
        self.assertFalse(portable.exists())
        symbols.touch()
        with self.assertRaisesRegex(ValueError, "Missing portable debug symbols"):
            release.build_portable(self.root, "v1.0.0", portable.parent)
        self.assertFalse(portable.exists())

    def test_existing_portable_is_not_overwritten(self):
        portable = self.assets()
        original = portable.read_bytes()
        with self.assertRaises(FileExistsError):
            release.build_portable(self.root, "v1.0.0", portable.parent)
        self.assertEqual(portable.read_bytes(), original)

    def test_notes_select_only_tagged_version(self):
        self.assertEqual(release.release_notes(self.root, "v1.0.0"), "### Added\n\n- First release\n")

    def test_version_mismatch_and_invalid_tags_fail(self):
        for tag in ["1.0.0", "v01.0.0", "v1.0.0-rc.1", "v1.0.1"]:
            with self.assertRaises(ValueError):
                release.validate_version(self.root, tag)
        self.write_json(self.root / "app/package.json", {"version": "0.1.0"})
        with self.assertRaisesRegex(ValueError, "app/package.json"):
            release.validate_version(self.root, "v1.0.0")

    def test_missing_or_empty_notes_fail(self):
        for content in ["## [Unreleased]\nFuture changes\n", "## [1.0.0]\n\n## [0.1.0]\nOld changes\n"]:
            (self.root / "CHANGELOG.md").write_text(content)
            with self.assertRaisesRegex(ValueError, "No release notes"):
                release.release_notes(self.root, "v1.0.0")

    def test_dated_heading_is_supported(self):
        (self.root / "CHANGELOG.md").write_text("## [1.0.0] - 2026-10-09\n\nRelease notes\n")
        self.assertEqual(release.release_notes(self.root, "v1.0.0"), "Release notes\n")

    def test_assets_exclude_old_versions_and_have_valid_checksums(self):
        self.assets()
        release.collect_files(self.root, "v1.0.0", self.output)
        self.assertEqual(len(list(self.output.iterdir())), 4)
        sums = (self.output / "SHA256SUMS.txt").read_bytes()
        self.assertNotIn(b"\r", sums)
        for line in sums.decode().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())
            self.assertNotIn("0.1.0", name)
        self.assertFalse(any("netease-island" in name for name in sums.decode()))

    def test_partial_build_fails(self):
        self.assets()
        msi = self.native / "target/release/bundle/msi/Nons_1.0.0_x64_zh-CN.msi"
        msi.unlink()
        with self.assertRaisesRegex(ValueError, "msi installer"):
            release.collect_files(self.root, "v1.0.0", self.output)
        msi.write_bytes(b"installer fixture")

    def test_nonempty_output_is_not_overwritten(self):
        self.assets()
        self.output.mkdir()
        existing = self.output / "existing.txt"
        existing.write_text("keep")
        with self.assertRaisesRegex(ValueError, "must be empty"):
            release.collect_files(self.root, "v1.0.0", self.output)
        self.assertEqual(existing.read_text(), "keep")

    def android_asset(self):
        config = release.read_json(self.native / "tauri.conf.json")
        config["bundle"]["createUpdaterArtifacts"] = True
        self.write_json(self.native / "tauri.conf.json", config)
        folder = self.root / ".local/android"
        folder.mkdir(parents=True)
        apk = folder / "Nons-1.0.0-android-arm64-debug.apk"
        apk.write_bytes(b"verified apk fixture")
        apk.with_name(apk.name + ".sig").write_text(
            "dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKc2lnbmF0dXJl\n", encoding="utf-8"
        )
        checksum = hashlib.sha256(apk.read_bytes()).hexdigest()
        apk.with_suffix(".apk.sha256").write_text(f"{checksum}  {apk.name}\n", encoding="ascii")
        (folder / "Nons-0.1.0-android-arm64-debug.apk").write_bytes(b"old apk")
        (folder / "Nons-1.0.0-android-arm64-debug-compat.apk").write_bytes(apk.read_bytes())
        return apk

    def linux_assets(self):
        bundle = self.native / "target/release/bundle"
        appimage = bundle / "appimage"
        deb = bundle / "deb"
        appimage.mkdir(parents=True)
        deb.mkdir(parents=True)
        (appimage / "Nons_1.0.0_amd64.AppImage").write_bytes(b"appimage fixture")
        (appimage / "Nons_1.0.0_amd64.AppImage.sig").write_text("untrusted comment: fixture\nsignature", encoding="utf-8")
        (deb / "Nons_1.0.0_amd64.deb").write_bytes(b"deb fixture")

    def test_linux_collection_includes_appimage_and_deb(self):
        self.linux_assets()
        release.collect_linux_files(self.root, "v1.0.0", self.output)
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {
                "Nons_1.0.0_amd64.AppImage",
                "Nons_1.0.0_amd64.AppImage.sig",
                "Nons_1.0.0_amd64.deb",
                "SHA256SUMS-linux.txt",
            },
        )
        for line in (self.output / "SHA256SUMS-linux.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def test_missing_linux_package_blocks_collection(self):
        self.linux_assets()
        (self.native / "target/release/bundle/deb/Nons_1.0.0_amd64.deb").unlink()
        with self.assertRaisesRegex(ValueError, "deb package"):
            release.collect_linux_files(self.root, "v1.0.0", self.output)

    def test_missing_linux_signature_blocks_collection(self):
        self.linux_assets()
        (self.native / "target/release/bundle/appimage/Nons_1.0.0_amd64.AppImage.sig").unlink()
        with self.assertRaisesRegex(ValueError, "appimage signature"):
            release.collect_linux_files(self.root, "v1.0.0", self.output)

    def linux_arm64_assets(self):
        bundle = self.native / "target/release/bundle"
        appimage = bundle / "appimage"
        deb = bundle / "deb"
        appimage.mkdir(parents=True)
        deb.mkdir(parents=True)
        (appimage / "Nons_1.0.0_aarch64.AppImage").write_bytes(b"arm64 appimage fixture")
        (appimage / "Nons_1.0.0_aarch64.AppImage.sig").write_text(
            "untrusted comment: fixture\nsignature", encoding="utf-8"
        )
        (deb / "Nons_1.0.0_arm64.deb").write_bytes(b"arm64 deb fixture")
        (appimage / "Nons_1.0.0_amd64.AppImage").write_bytes(b"x64 appimage fixture")

    def test_linux_arm64_collection_uses_arm64_packages_and_checksums(self):
        self.linux_arm64_assets()
        release.collect_linux_files(self.root, "v1.0.0", self.output, arch="arm64")
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {
                "Nons_1.0.0_aarch64.AppImage",
                "Nons_1.0.0_aarch64.AppImage.sig",
                "Nons_1.0.0_arm64.deb",
                "SHA256SUMS-linux-arm64.txt",
            },
        )
        for line in (self.output / "SHA256SUMS-linux-arm64.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def test_missing_linux_arm64_package_blocks_collection(self):
        self.linux_arm64_assets()
        (self.native / "target/release/bundle/deb/Nons_1.0.0_arm64.deb").unlink()
        with self.assertRaisesRegex(ValueError, "deb package"):
            release.collect_linux_files(self.root, "v1.0.0", self.output, arch="arm64")
        self.assertFalse(self.output.exists())

    def windows_arm64_assets(self):
        config = release.read_json(self.native / "tauri.conf.json")
        config["bundle"]["createUpdaterArtifacts"] = True
        self.write_json(self.native / "tauri.conf.json", config)
        bundle = self.native / "target/aarch64-pc-windows-msvc/release/bundle"
        for directory, name in [
            ("msi", "Nons_1.0.0_arm64_zh-CN.msi"),
            ("nsis", "Nons_1.0.0_arm64-setup.exe"),
        ]:
            folder = bundle / directory
            folder.mkdir(parents=True)
            (folder / name).write_bytes(b"arm64 installer fixture")
            (folder / (name + ".sig")).write_text(
                "untrusted comment: fixture\nsignature", encoding="utf-8"
            )
        executable = self.native / "target/aarch64-pc-windows-msvc/release/Nons.exe"
        executable.write_bytes(b"arm64 executable fixture")
        executable.with_suffix(".pdb").write_bytes(b"arm64 debug symbols")
        return release.build_portable(
            self.root,
            "v1.0.0",
            bundle / "portable",
            "aarch64-pc-windows-msvc",
            "arm64",
        )

    def test_windows_arm64_portable_uses_target_directory_and_arm64_name(self):
        portable = self.windows_arm64_assets()
        self.assertEqual(portable.name, "Nons_1.0.0_windows_arm64_portable.zip")
        with zipfile.ZipFile(portable) as archive:
            prefix = "Nons_1.0.0_windows_arm64_portable/"
            self.assertIn(prefix + "Nons.exe", archive.namelist())
            self.assertIn("Windows ARM64 免安装版", archive.read(prefix + "README.txt").decode())

    def test_windows_arm64_collection_uses_target_directory_and_arm64_checksums(self):
        self.windows_arm64_assets()
        release.collect_files(
            self.root, "v1.0.0", self.output, "aarch64-pc-windows-msvc", "arm64"
        )
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {
                "Nons_1.0.0_arm64_zh-CN.msi",
                "Nons_1.0.0_arm64_zh-CN.msi.sig",
                "Nons_1.0.0_arm64-setup.exe",
                "Nons_1.0.0_arm64-setup.exe.sig",
                "Nons_1.0.0_windows_arm64_portable.zip",
                "SHA256SUMS-windows-arm64.txt",
            },
        )
        for line in (self.output / "SHA256SUMS-windows-arm64.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def mac_assets(self, arch="aarch64", target=None):
        config = release.read_json(self.native / "tauri.conf.json")
        config["bundle"]["createUpdaterArtifacts"] = True
        self.write_json(self.native / "tauri.conf.json", config)
        target_directory = self.native / "target"
        if target:
            target_directory = target_directory / target
        bundle = target_directory / "release/bundle"
        dmg = bundle / "dmg"
        macos = bundle / "macos"
        dmg.mkdir(parents=True)
        macos.mkdir(parents=True)
        (dmg / f"Nons_1.0.0_{arch}.dmg").write_bytes(b"dmg fixture")
        (dmg / f"Nons_0.1.0_{arch}.dmg").write_bytes(b"old dmg")
        archive = macos / "Nons.app.tar.gz"
        archive.write_bytes(b"updater archive fixture")
        archive.with_name(archive.name + ".sig").write_text(
            "untrusted comment: fixture\nsignature", encoding="utf-8"
        )
        return dmg / f"Nons_1.0.0_{arch}.dmg"

    def test_mac_collection_includes_dmg_updater_archive_and_signature(self):
        self.mac_assets()
        release.collect_mac_files(self.root, "v1.0.0", self.output)
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {
                "Nons_1.0.0_aarch64.dmg",
                "Nons_1.0.0_aarch64.app.tar.gz",
                "Nons_1.0.0_aarch64.app.tar.gz.sig",
                "SHA256SUMS-mac-aarch64.txt",
            },
        )
        for line in (self.output / "SHA256SUMS-mac-aarch64.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def test_mac_collection_without_updater_artifacts_collects_only_dmg(self):
        dmg = self.mac_assets()
        config = release.read_json(self.native / "tauri.conf.json")
        config["bundle"]["createUpdaterArtifacts"] = False
        self.write_json(self.native / "tauri.conf.json", config)
        release.collect_mac_files(self.root, "v1.0.0", self.output)
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {dmg.name, "SHA256SUMS-mac-aarch64.txt"},
        )

    def test_mac_collection_uses_target_directory_and_arch_names(self):
        self.mac_assets(arch="x64", target="x86_64-apple-darwin")
        release.collect_mac_files(self.root, "v1.0.0", self.output, "x86_64-apple-darwin")
        self.assertEqual(
            {path.name for path in self.output.iterdir()},
            {
                "Nons_1.0.0_x64.dmg",
                "Nons_1.0.0_x64.app.tar.gz",
                "Nons_1.0.0_x64.app.tar.gz.sig",
                "SHA256SUMS-mac-x64.txt",
            },
        )
        for line in (self.output / "SHA256SUMS-mac-x64.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def test_missing_mac_dmg_blocks_collection(self):
        self.mac_assets()
        (self.native / "target/release/bundle/dmg/Nons_1.0.0_aarch64.dmg").unlink()
        with self.assertRaisesRegex(ValueError, "macOS dmg"):
            release.collect_mac_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_missing_mac_updater_signature_blocks_collection(self):
        self.mac_assets()
        (self.native / "target/release/bundle/macos/Nons.app.tar.gz.sig").unlink()
        with self.assertRaisesRegex(ValueError, "updater signature"):
            release.collect_mac_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_android_collection_only_includes_verified_current_apk_and_signature(self):
        apk = self.android_asset()
        release.collect_android_files(self.root, "v1.0.0", self.output)
        self.assertEqual(
            {p.name for p in self.output.iterdir()},
            {apk.name, apk.name + ".sig", "SHA256SUMS-android.txt"},
        )
        checksums = (self.output / "SHA256SUMS-android.txt").read_bytes()
        self.assertNotIn(b"\r", checksums)
        lines = checksums.decode().splitlines()
        self.assertEqual(len(lines), 2)
        for line in lines:
            digest, name = line.split("  ")
            self.assertEqual(digest, hashlib.sha256((self.output / name).read_bytes()).hexdigest())

    def test_android_collection_prefers_signed_release_apk(self):
        apk = self.android_asset()
        release_apk = self.root / ".local/android/Nons-1.0.0-android-arm64-release.apk"
        release_apk.write_bytes(b"signed release apk fixture")
        release_apk.with_name(release_apk.name + ".sig").write_text(
            "dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKc2lnbmF0dXJl\n", encoding="utf-8"
        )
        checksum = hashlib.sha256(release_apk.read_bytes()).hexdigest()
        release_apk.with_suffix(".apk.sha256").write_text(
            f"{checksum}  {release_apk.name}\n", encoding="ascii"
        )

        release.collect_android_files(self.root, "v1.0.0", self.output)

        self.assertEqual(
            {p.name for p in self.output.iterdir()},
            {release_apk.name, release_apk.name + ".sig", "SHA256SUMS-android.txt"},
        )

    def test_missing_android_updater_signature_blocks_collection(self):
        apk = self.android_asset()
        apk.with_name(apk.name + ".sig").unlink()
        with self.assertRaisesRegex(ValueError, "Missing updater signature"):
            release.collect_android_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_missing_android_apk_or_checksum_blocks_collection(self):
        apk = self.android_asset()
        apk.unlink()
        with self.assertRaisesRegex(ValueError, "Missing verified Android"):
            release.collect_android_files(self.root, "v1.0.0", self.output)
        apk.write_bytes(b"fixture")
        apk.with_suffix(".apk.sha256").unlink()
        with self.assertRaisesRegex(ValueError, "Missing verified Android"):
            release.collect_android_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_android_mutated_after_build_is_rejected(self):
        apk = self.android_asset()
        apk.write_bytes(b"modified apk")
        with self.assertRaisesRegex(ValueError, "checksum does not match"):
            release.collect_android_files(self.root, "v1.0.0", self.output)
        self.assertFalse(self.output.exists())

    def test_android_collection_preserves_existing_output(self):
        self.android_asset()
        self.output.mkdir()
        existing = self.output / "existing.txt"
        existing.write_text("keep")
        with self.assertRaisesRegex(ValueError, "must be empty"):
            release.collect_android_files(self.root, "v1.0.0", self.output)
        self.assertEqual(existing.read_text(), "keep")


if __name__ == "__main__":
    unittest.main()

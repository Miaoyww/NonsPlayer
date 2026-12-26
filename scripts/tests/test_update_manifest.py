import base64
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("update_manifest", Path(__file__).resolve().parents[1] / "update-manifest.py")
updater = importlib.util.module_from_spec(spec)
spec.loader.exec_module(updater)


class UpdaterManifestTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.assets = Path(self.temporary.name)
        self.installer = self.assets / "Nons_1.4.0_x64-setup.exe"
        self.installer.write_bytes(b"installer")
        self.signature = self.installer.with_name(self.installer.name + ".sig")
        self.signature.write_text(base64.b64encode(b"untrusted comment: fixture\nsignature").decode())

    def test_mirror_and_github_use_identical_signed_artifact(self):
        mirror = updater.manifest("v1.4.0", self.assets, "更新说明", "https://download.miaoyww.top/nons/releases/v1.4.0", "2026-10-16T00:00:00Z")
        github = updater.manifest("v1.4.0", self.assets, "更新说明", "https://github.com/Miaoyww/Nons/releases/download/v1.4.0", mirror["pub_date"])
        self.assertEqual(mirror["version"], "1.4.0")
        self.assertEqual(mirror["notes"], "更新说明")
        self.assertEqual(mirror["pub_date"], github["pub_date"])
        m = mirror["platforms"]["windows-x86_64"]
        g = github["platforms"]["windows-x86_64"]
        self.assertEqual(m["signature"], g["signature"])
        self.assertTrue(m["url"].startswith("https://download.miaoyww.top/nons/releases/v1.4.0/"))
        self.assertTrue(g["url"].startswith("https://github.com/Miaoyww/Nons/releases/download/v1.4.0/"))

    def test_missing_signatures_stale_versions_and_insecure_urls_fail(self):
        for tag, url in [("v1.4.1", "https://example.com"), ("v1.4.0", "http://example.com"), ("../v1.4.0", "https://example.com")]:
            with self.assertRaises(ValueError):
                updater.manifest(tag, self.assets, "", url)
        self.signature.unlink()
        with self.assertRaises(FileNotFoundError):
            updater.manifest("v1.4.0", self.assets, "", "https://example.com")

    def test_corrupt_signature_fails(self):
        self.signature.write_text("invalid signature")
        with self.assertRaises(ValueError):
            updater.manifest("v1.4.0", self.assets, "", "https://example.com")

    def test_linux_appimage_and_signature_are_published(self):
        linux = self.assets / "linux"
        linux.mkdir()
        appimage = linux / "Nons_1.4.0_amd64.AppImage"
        appimage.write_bytes(b"appimage")
        appimage.with_name(appimage.name + ".sig").write_text(
            base64.b64encode(b"untrusted comment: fixture\nsignature").decode(),
            encoding="utf-8",
        )
        value = updater.manifest(
            "v1.4.0",
            self.assets,
            "更新说明",
            "https://download.miaoyww.top/nons/releases/v1.4.0",
            linux_assets=linux,
        )
        entry = value["platforms"]["linux-x86_64-appimage"]
        self.assertEqual(
            entry["url"],
            "https://download.miaoyww.top/nons/releases/v1.4.0/Nons_1.4.0_amd64.AppImage",
        )
        self.assertTrue(entry["signature"])

    def test_android_apk_and_signature_are_published(self):
        android = self.assets / "android"
        android.mkdir()
        apk = android / "Nons-1.4.0-android-arm64-release.apk"
        apk.write_bytes(b"apk")
        apk.with_name(apk.name + ".sig").write_text(
            base64.b64encode(b"untrusted comment: fixture\nsignature").decode(),
            encoding="utf-8",
        )
        value = updater.manifest(
            "v1.4.0",
            self.assets,
            "更新说明",
            "https://download.miaoyww.top/nons/releases/v1.4.0",
            android_assets=android,
        )
        entry = value["platforms"]["android-aarch64"]
        self.assertEqual(
            entry["url"],
            "https://download.miaoyww.top/nons/releases/v1.4.0/Nons-1.4.0-android-arm64-release.apk",
        )
        self.assertTrue(entry["signature"])

    def test_windows_and_linux_arm64_assets_are_published(self):
        windows = self.assets / "windows-arm64"
        windows.mkdir()
        installer = windows / "Nons_1.4.0_arm64-setup.exe"
        installer.write_bytes(b"installer")
        installer.with_name(installer.name + ".sig").write_text(
            base64.b64encode(b"untrusted comment: fixture\nsignature").decode(),
            encoding="utf-8",
        )
        linux = self.assets / "linux-arm64"
        linux.mkdir()
        appimage = linux / "Nons_1.4.0_aarch64.AppImage"
        appimage.write_bytes(b"appimage")
        appimage.with_name(appimage.name + ".sig").write_text(
            base64.b64encode(b"untrusted comment: fixture\nsignature").decode(),
            encoding="utf-8",
        )
        value = updater.manifest(
            "v1.4.0",
            self.assets,
            "更新说明",
            "https://download.miaoyww.top/nons/releases/v1.4.0",
            windows_arm64_assets=windows,
            linux_arm64_assets=linux,
        )
        windows_entry = value["platforms"]["windows-aarch64"]
        self.assertEqual(
            windows_entry["url"],
            "https://download.miaoyww.top/nons/releases/v1.4.0/Nons_1.4.0_arm64-setup.exe",
        )
        self.assertTrue(windows_entry["signature"])
        linux_entry = value["platforms"]["linux-aarch64-appimage"]
        self.assertEqual(
            linux_entry["url"],
            "https://download.miaoyww.top/nons/releases/v1.4.0/Nons_1.4.0_aarch64.AppImage",
        )
        self.assertTrue(linux_entry["signature"])

    def test_incomplete_windows_arm64_assets_fail(self):
        windows = self.assets / "windows-arm64"
        windows.mkdir()
        with self.assertRaisesRegex(ValueError, "Windows ARM64 NSIS installer"):
            updater.manifest(
                "v1.4.0", self.assets, "", "https://example.com", windows_arm64_assets=windows
            )

    def test_missing_linux_arm64_appimage_fails(self):
        linux = self.assets / "linux-arm64"
        linux.mkdir()
        with self.assertRaisesRegex(ValueError, "Missing Linux ARM64 AppImage"):
            updater.manifest(
                "v1.4.0", self.assets, "", "https://example.com", linux_arm64_assets=linux
            )

    def test_missing_android_apk_or_signature_fails(self):
        android = self.assets / "android"
        android.mkdir()
        with self.assertRaisesRegex(ValueError, "Missing Android APK"):
            updater.manifest(
                "v1.4.0", self.assets, "", "https://example.com", android_assets=android
            )
        (android / "Nons-1.4.0-android-arm64-release.apk").write_bytes(b"apk")
        with self.assertRaises(FileNotFoundError):
            updater.manifest(
                "v1.4.0", self.assets, "", "https://example.com", android_assets=android
            )

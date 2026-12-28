param(
    [ValidateSet('init', 'check', 'build')][string]$Task = 'build',
    [string]$JavaHome = $env:JAVA_HOME,
    [switch]$Vite,
    [switch]$Release
)
$ErrorActionPreference = 'Stop'
$nonsRoot = Split-Path $PSScriptRoot -Parent
$nonsAndroid = Join-Path $nonsRoot '.local/android'
$nonsNdkVersion = '27.2.12479018'
if ($Vite -and $Release) { throw 'Android Vite debug cannot be combined with -Release.' }
if ($Vite -and $Task -ne 'build') { throw 'Android Vite debug is only available with the build task.' }
if (-not $JavaHome) {
    $nonsJdks = Get-ChildItem 'C:/Program Files/Java' -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like 'jdk-21*' } | Sort-Object Name -Descending
    if ($nonsJdks) { $JavaHome = $nonsJdks[0].FullName }
}
if (-not $JavaHome -or -not (Test-Path -LiteralPath (Join-Path $JavaHome 'bin/java.exe'))) {
    throw 'Provide a JDK via JAVA_HOME or -JavaHome. Android Studio is not required.'
}
$env:JAVA_HOME = $JavaHome
$env:ANDROID_HOME = Join-Path $nonsAndroid 'sdk'
$env:ANDROID_SDK_ROOT = $env:ANDROID_HOME
$env:NDK_HOME = Join-Path $env:ANDROID_HOME "ndk/$nonsNdkVersion"
$nonsNdkHost = Join-Path $env:NDK_HOME 'toolchains/llvm/prebuilt/windows-x86_64'
$nonsNdkSysroot = (Join-Path $nonsNdkHost 'sysroot').Replace('\', '/')
$nonsClangResource = Get-ChildItem (Join-Path $nonsNdkHost 'lib/clang') -Directory |
    Sort-Object Name -Descending | Select-Object -First 1
$nonsClangResourceDir = $nonsClangResource.FullName.Replace('\', '/')
$env:BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android = "--sysroot=$nonsNdkSysroot --target=aarch64-linux-android26 -resource-dir=$nonsClangResourceDir"
$env:GRADLE_USER_HOME = Join-Path $nonsAndroid 'gradle'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
# Android release ships without native debug data; desktop release keeps its
# line tables for backtraces. Keep a symbol table only when it is useful for
# ad-hoc native inspection, not the full DWARF payload.
$env:CARGO_PROFILE_RELEASE_DEBUG = '0'
$env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'
$nonsInheritedRustflags = $env:RUSTFLAGS
# Android's page-size linker flag is only valid for the native Android target.
# The Android beforeBuildCommand also builds wasm32 adapters, whose rust-lld
# rejects Android linker arguments.
$env:RUSTFLAGS = $null
$nonsAndroidRustflags = (@(
    $nonsInheritedRustflags
    '-C link-arg=-Wl,-z,max-page-size=16384'
) | Where-Object { $_ }) -join ' '
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = $nonsAndroidRustflags
$env:NONS_PLATFORM = 'android'
$env:PATH = (Join-Path $JavaHome 'bin') + ';' + (Join-Path $env:ANDROID_HOME 'platform-tools') + ';' + $env:PATH
Push-Location $nonsRoot
try {
    if ($Task -eq 'init') {
        & pnpm --dir app tauri android init --ci
        exit $LASTEXITCODE
    }
    if ($Task -eq 'check') {
        $nonsClang = Join-Path $nonsNdkHost 'bin/aarch64-linux-android26-clang.cmd'
        $env:CC_aarch64_linux_android = $nonsClang
        $env:AR_aarch64_linux_android = Join-Path $nonsNdkHost 'bin/llvm-ar.exe'
        $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $nonsClang
        & cargo check --manifest-path app/src-tauri/Cargo.toml --lib --target aarch64-linux-android
    } else {
        if ($Vite) {
            Write-Host 'Starting Android Vite debug using build.devUrl (Vite).'
            & pnpm --dir app tauri android dev
            if ($LASTEXITCODE -ne 0) { throw "Android Vite debug failed with exit code $LASTEXITCODE" }
            exit $LASTEXITCODE
        }
        $nonsBuildType = if ($Release) { 'release' } else { 'debug' }
        $nonsKeystoreProperties = Join-Path $nonsRoot 'app/src-tauri/gen/android/keystore.properties'
        if ($Release) {
            $nonsLocalSigningEnv = Join-Path $nonsAndroid 'android-signing.env'
            if (-not $env:ANDROID_KEYSTORE_PATH -and (Test-Path -LiteralPath $nonsLocalSigningEnv)) {
                $nonsLocalSigning = @{}
                foreach ($nonsLine in Get-Content -LiteralPath $nonsLocalSigningEnv) {
                    $nonsParts = $nonsLine -split '=', 2
                    if ($nonsParts.Count -eq 2) { $nonsLocalSigning[$nonsParts[0]] = $nonsParts[1] }
                }
                $env:ANDROID_KEY_ALIAS = $nonsLocalSigning['ANDROID_KEY_ALIAS']
                $env:ANDROID_KEY_PASSWORD = $nonsLocalSigning['ANDROID_KEY_PASSWORD']
                $env:ANDROID_KEYSTORE_PATH = $nonsLocalSigning['ANDROID_KEYSTORE_PATH']
            }
            if (-not $env:ANDROID_KEY_ALIAS -or -not $env:ANDROID_KEY_PASSWORD -or -not $env:ANDROID_KEYSTORE_PATH) {
                throw 'Android release signing requires ANDROID_KEY_ALIAS, ANDROID_KEY_PASSWORD, and ANDROID_KEYSTORE_PATH.'
            }
            if (-not (Test-Path -LiteralPath $env:ANDROID_KEYSTORE_PATH -PathType Leaf)) {
                throw 'Android release keystore file does not exist.'
            }
            $nonsStoreFile = $env:ANDROID_KEYSTORE_PATH.Replace('\', '/')
            $nonsProperties = @(
                "keyAlias=$($env:ANDROID_KEY_ALIAS)"
                "password=$($env:ANDROID_KEY_PASSWORD)"
                "storeFile=$nonsStoreFile"
            ) -join "`n"
            [System.IO.File]::WriteAllText($nonsKeystoreProperties, $nonsProperties + "`n", [System.Text.UTF8Encoding]::new($false))
        }
        # Tauri invokes the configured beforeBuildCommand first; keep RUSTFLAGS
        # empty so the WASM adapter builds do not inherit Android linker flags.
        $nonsBuildArgs = @('tauri', 'android', 'build', '--apk', '--target', 'aarch64', '--ci')
        if (-not $Release) { $nonsBuildArgs += '--debug' }
        & pnpm --dir app @nonsBuildArgs
        if ($LASTEXITCODE -ne 0) { throw "Android $nonsBuildType build failed with exit code $LASTEXITCODE" }
        $nonsApk = Join-Path $nonsRoot "app/src-tauri/gen/android/app/build/outputs/apk/universal/$nonsBuildType/app-universal-$nonsBuildType.apk"
        & python scripts/verify-android-apk.py $nonsApk
        if ($LASTEXITCODE -ne 0) { throw "Android $nonsBuildType APK verification failed with exit code $LASTEXITCODE" }
        if ($Release) {
            $nonsMaxApkMiB = 64
            $nonsApkMiB = [math]::Round((Get-Item -LiteralPath $nonsApk).Length / 1MB, 2)
            if ($nonsApkMiB -gt $nonsMaxApkMiB) {
                throw "Android release APK is too large: $nonsApkMiB MiB (limit: $nonsMaxApkMiB MiB)"
            }
            Write-Host "APK size: $nonsApkMiB MiB"
        }
        $nonsSignature = & (Join-Path $env:ANDROID_HOME 'build-tools/37.0.0/apksigner.bat') verify --verbose --print-certs $nonsApk
        if ($LASTEXITCODE -ne 0) { throw "Android $nonsBuildType APK signature verification failed with exit code $LASTEXITCODE" }
        $nonsSignature | Write-Host
        # Default verification starts at minSdk 26 and can skip the V1 scheme.
        # Verify at API 23 as well to explicitly test the JAR signature.
        $nonsJarSignature = & (Join-Path $env:ANDROID_HOME 'build-tools/37.0.0/apksigner.bat') verify --verbose --min-sdk-version 23 $nonsApk 2>$null
        if ($LASTEXITCODE -ne 0) { throw "Android $nonsBuildType APK legacy signature verification failed with exit code $LASTEXITCODE" }
        foreach ($nonsScheme in @('v1', 'v2', 'v3')) {
            if (-not ($nonsJarSignature -match "Verified using $nonsScheme scheme .*: true")) {
                throw "APK is missing required $nonsScheme signature"
            }
        }
        & (Join-Path $env:ANDROID_HOME 'build-tools/37.0.0/zipalign.exe') -c -P 16 4 $nonsApk
        if ($LASTEXITCODE -ne 0) { throw "Android $nonsBuildType APK zip alignment verification failed with exit code $LASTEXITCODE" }
        $nonsVersion = (Get-Content -Raw 'app/package.json' | ConvertFrom-Json).version
        $nonsOutput = Join-Path $nonsAndroid "Nons-$nonsVersion-android-arm64-$nonsBuildType.apk"
        Copy-Item -LiteralPath $nonsApk -Destination $nonsOutput
        Copy-Item -LiteralPath $nonsApk -Destination (Join-Path $nonsAndroid "Nons-$nonsVersion-android-arm64-$nonsBuildType-compat.apk")
        $nonsHash = [System.Security.Cryptography.SHA256]::Create()
        $nonsStream = [System.IO.File]::OpenRead($nonsOutput)
        try {
            $nonsDigest = ([BitConverter]::ToString($nonsHash.ComputeHash($nonsStream))).Replace('-', '').ToLowerInvariant()
        } finally {
            $nonsStream.Dispose()
            $nonsHash.Dispose()
        }
        Set-Content -LiteralPath "$nonsOutput.sha256" -Value "$nonsDigest  $(Split-Path $nonsOutput -Leaf)" -Encoding ascii
        if ($Release) {
            if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
                throw 'Android release signing requires TAURI_SIGNING_PRIVATE_KEY for the updater signature.'
            }
            & pnpm --dir app tauri signer sign $nonsOutput --app-version $nonsVersion
            if ($LASTEXITCODE -ne 0) { throw "Android updater signature failed with exit code $LASTEXITCODE" }
            if (-not (Test-Path -LiteralPath "$nonsOutput.sig" -PathType Leaf)) {
                throw 'Android updater signature is missing'
            }
        }
        Write-Host "APK: $nonsOutput"
    }
    exit $LASTEXITCODE
} finally {
    Pop-Location
}

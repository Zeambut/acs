$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$Root = Split-Path -Parent $PSScriptRoot
$BuildToolsDir = Join-Path $Root "tools\android-build"
$AndroidJar = Join-Path $BuildToolsDir "android.jar"
$R8Jar = Join-Path $BuildToolsDir "r8-8.7.18.jar"
$SrcDir = Join-Path $PSScriptRoot "src"
$ClassesDir = Join-Path $PSScriptRoot "build\classes"
$OutJar = Join-Path $Root "tools\asc-server.jar"

New-Item -ItemType Directory -Force -Path $BuildToolsDir | Out-Null
New-Item -ItemType Directory -Force -Path $ClassesDir | Out-Null

# 1. Fetch portable r8.jar if missing (no Android SDK install needed)
if (-not (Test-Path $R8Jar)) {
    Write-Host "Downloading r8-8.7.18.jar (~17 MB)..."
    Invoke-WebRequest -Uri "https://dl.google.com/dl/android/maven2/com/android/tools/r8/8.7.18/r8-8.7.18.jar" -OutFile $R8Jar -UseBasicParsing
}

# 2. Fetch portable android.jar (API 35) if missing
if (-not (Test-Path $AndroidJar)) {
    $PlatformZip = Join-Path $BuildToolsDir "platform-35_r02.zip"
    Write-Host "Downloading Android Platform 35 android.jar (~60 MB zip, extracting only android.jar)..."
    Invoke-WebRequest -Uri "https://dl.google.com/android/repository/platform-35_r02.zip" -OutFile $PlatformZip -UseBasicParsing
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($PlatformZip)
    $entry = $zip.Entries | Where-Object { $_.FullName -like "*/android.jar" } | Select-Object -First 1
    if (-not $entry) {
        $zip.Dispose()
        throw "android.jar not found inside platform-35_r02.zip"
    }
    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $AndroidJar, $true)
    $zip.Dispose()
    Remove-Item $PlatformZip -Force
}

# 3. Compile Java sources against android.jar using JDK javac
Write-Host "Compiling Java server sources..."
$javaFiles = Get-ChildItem -Path $SrcDir -Recurse -Filter "*.java" | ForEach-Object { $_.FullName }
if (-not $javaFiles) {
    throw "No Java source files found in $SrcDir"
}

Remove-Item -Path "$ClassesDir\*" -Recurse -Force -ErrorAction SilentlyContinue
& javac --release 8 -encoding UTF-8 -cp $AndroidJar -d $ClassesDir @javaFiles
if ($LASTEXITCODE -ne 0) {
    throw "javac failed with exit code $LASTEXITCODE"
}

# 4. Convert .class -> classes.dex inside tools/asc-server.jar using D8
Write-Host "Packaging DEX into $OutJar..."
$classFiles = Get-ChildItem -Path $ClassesDir -Recurse -Filter "*.class" | ForEach-Object { $_.FullName }
& java -cp $R8Jar com.android.tools.r8.D8 --min-api 26 --lib $AndroidJar --output $OutJar @classFiles
if ($LASTEXITCODE -ne 0) {
    throw "D8 failed with exit code $LASTEXITCODE"
}

Write-Host "Successfully built $OutJar ($([math]::Round((Get-Item $OutJar).Length / 1KB, 1)) KB)"

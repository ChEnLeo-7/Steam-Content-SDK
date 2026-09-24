# Runs the C ABI conformance check on Windows, where `scripts/check-abi.sh` cannot: that script needs
# `cc`, `nm`, and `readelf`, and this host builds with MSVC. The checks are the same ones and read the same
# source-controlled files - the layout asserts and the runtime ABI walk in test-sources/native/abi, and the
# public-symbol allowlist in public-symbols.txt.
#
# One arm is deliberately absent rather than faked: the POSIX check compares the static archive's global
# `sc_*` definitions through `nm`, and a COFF archive plus Rust's Windows system libraries have no
# equivalent in this form. The dynamic export table, which is what a C host actually links against, is
# checked here in full.
[CmdletBinding()]
param(
  [string]$Root = 'F:\AI-Studio\Wallhub-Release-2.0\build-worker\sdk-source',
  [string]$Target = 'x86_64-pc-windows-msvc',
  [switch]$SkipBuild
)

$ErrorActionPreference = 'Continue'
$steps = New-Object System.Collections.Generic.List[string]

function Fail([string]$name, [string]$detail) {
  Write-Output ("SC_WIN_ABI_{0}=FAILED {1}" -f $name, $detail)
  exit 1
}

if (-not (Test-Path -LiteralPath $Root)) { Fail 'ROOT' "missing $Root" }
$abiDir = Join-Path $Root 'test-sources\native\abi'
foreach ($file in @('abi_layout.c', 'abi_runtime.c', 'public-symbols.txt')) {
  if (-not (Test-Path -LiteralPath (Join-Path $abiDir $file))) { Fail 'SOURCES' "missing $file" }
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere)) { Fail 'VSWHERE' 'vswhere.exe not found' }
$vsPath = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath) |
  Select-Object -First 1
if (-not $vsPath) { Fail 'VCVARS' 'no Visual Studio installation with the C++ tools' }
$vcvars = Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'
if (-not (Test-Path -LiteralPath $vcvars)) { Fail 'VCVARS' "missing $vcvars" }
Write-Output ("SC_WIN_ABI_VCVARS=OK {0}" -f $vcvars)

if (-not $SkipBuild) {
  $env:Path += ';C:\Users\Test\.cargo\bin'
  Push-Location $Root
  try {
    & cargo build -p sc-content-ffi --offline --locked 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) { Fail 'BUILD' "cargo build exited $LASTEXITCODE" }
  } finally { Pop-Location }
}
$dll = Join-Path $Root "target\debug\sc_content_ffi.dll"
$importLib = Join-Path $Root "target\debug\sc_content_ffi.dll.lib"
if (-not (Test-Path -LiteralPath $dll)) { Fail 'DLL' "missing $dll" }
if (-not (Test-Path -LiteralPath $importLib)) { Fail 'IMPORTLIB' "missing $importLib" }

# The compiles, the two runs, and the export dump all happen inside one batch file so the Visual Studio
# environment applies to every step; each step reports its own exit code through a distinct number.
$work = Join-Path $env:TEMP 'sc-abi-msvc'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$exports = Join-Path $work 'exports.txt'
$batch = @"
@echo off
call "$vcvars" >nul
cd /d "$Root"
cl /nologo /std:c11 /W4 /WX /I bindings\cpp\include /Fe:"$work\abi-layout.exe" test-sources\native\abi\abi_layout.c
if errorlevel 1 exit /b 91
"$work\abi-layout.exe"
if errorlevel 1 exit /b 92
cl /nologo /std:c11 /W4 /WX /I bindings\cpp\include /Fe:"$work\abi-runtime.exe" test-sources\native\abi\abi_runtime.c "$importLib"
if errorlevel 1 exit /b 93
set "PATH=$Root\target\debug;%PATH%"
"$work\abi-runtime.exe"
if errorlevel 1 exit /b 94
dumpbin /nologo /exports "$dll" > "$exports"
if errorlevel 1 exit /b 95
exit /b 0
"@
$batchPath = Join-Path $work 'run.bat'
Set-Content -LiteralPath $batchPath -Value $batch -Encoding ASCII
& cmd /c $batchPath
$code = $LASTEXITCODE
switch ($code) {
  0  {
    Write-Output 'SC_WIN_ABI_LAYOUT=OK'
    Write-Output 'SC_WIN_ABI_RUNTIME=OK'
  }
  91 { Fail 'LAYOUT_COMPILE' 'cl refused abi_layout.c' }
  92 { Fail 'LAYOUT_RUN' 'abi_layout.exe returned non-zero' }
  93 { Fail 'RUNTIME_LINK' 'cl refused to link abi_runtime.c against the import library' }
  94 { Fail 'RUNTIME_RUN' 'abi_runtime.exe returned non-zero' }
  95 { Fail 'EXPORTS' 'dumpbin failed' }
  default { Fail 'BATCH' "unexpected exit $code" }
}

$expected = Get-Content -LiteralPath (Join-Path $abiDir 'public-symbols.txt') |
  Where-Object { $_ -like 'sc_*' } |
  Sort-Object -Unique
$actual = Get-Content -LiteralPath $exports |
  ForEach-Object { $fields = $_ -split '\s+' | Where-Object { $_ -ne '' }; if ($fields.Count -ge 4) { $fields[3] } } |
  Where-Object { $_ -like 'sc_*' } |
  Sort-Object -Unique

$missing = $expected | Where-Object { $_ -notin $actual }
$extra = $actual | Where-Object { $_ -notin $expected }
if ($missing -or $extra) {
  Write-Output ("SC_WIN_ABI_SYMBOLS_MISSING={0}" -f ($missing -join ','))
  Write-Output ("SC_WIN_ABI_SYMBOLS_EXTRA={0}" -f ($extra -join ','))
  Fail 'SYMBOLS' 'the exported sc_* set differs from the allowlist'
}

# `-like '?*'` would match every name, because `?` is PowerShell's single-character wildcard; the
# mangling prefixes are matched as regular expressions instead.
$mangled = $actual | Where-Object { $_ -match '^\?' -or $_ -match '^_Z' }
if ($mangled) { Fail 'MANGLED' ("C++-mangled exports: " + ($mangled -join ',')) }

Write-Output ("SC_WIN_ABI_SYMBOLS=OK count={0}" -f $actual.Count)
Write-Output 'SC_WIN_ABI_STATIC=SKIPPED (the POSIX check covers the static archive; COFF has no equivalent here)'
Write-Output 'SC_WIN_ABI_CONFORMANCE=OK layout, exports, mangling, runtime'
exit 0

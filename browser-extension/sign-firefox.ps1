# Sign the extension for Firefox (yours only, not listed on addons.mozilla.org)
# and open the signed .xpi so Firefox installs it — one command per version.
#
# Once: make an account on addons.mozilla.org, create API keys under
# Tools → Manage API Keys, and keep them in your user environment (not in
# this folder):
#   setx AMO_JWT_ISSUER "user:12345:67"
#   setx AMO_JWT_SECRET "abc…"
# (open a new terminal after setx). Needs Node.js (npx fetches web-ext).
#
# Then each time:  .\sign-firefox.ps1          (bumps 0.4.0 → 0.4.1)
#                  .\sign-firefox.ps1 -Minor   (0.4.1 → 0.5.0)
#                  .\sign-firefox.ps1 -Check   (only checks it as Mozilla
#                                               will: no keys, no new version)
#                  .\sign-firefox.ps1 -Unsigned (an unsigned .xpi, no keys, no
#                                               new version, no Mozilla: for
#                                               Developer Edition or Nightly
#                                               with xpinstall.signatures.required
#                                               set to false in about:config)
#
# What is signed is a copy made for Firefox: the manifest's
# "background.service_worker" is Chrome's (Firefox runs "background.scripts"
# and warns about it), so the copy leaves it out. This folder keeps both,
# for loading it as it is in either browser.
param([switch]$Minor, [switch]$NoBump, [switch]$Check, [switch]$Unsigned)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if (-not $Check -and -not $Unsigned -and (-not $env:AMO_JWT_ISSUER -or -not $env:AMO_JWT_SECRET)) {
    throw "Set AMO_JWT_ISSUER and AMO_JWT_SECRET first (see the top of this script)."
}

# Mozilla signs each version once: a new one each time. An unsigned build
# never goes to Mozilla, so it keeps the version.
$manifestPath = Join-Path $PSScriptRoot "manifest.json"
$text = [IO.File]::ReadAllText($manifestPath)
$m = [regex]::Match($text, '"version":\s*"(\d+)\.(\d+)\.(\d+)"')
if (-not $m.Success) { throw "No version like 1.2.3 in manifest.json" }
$version = "$($m.Groups[1].Value).$($m.Groups[2].Value).$($m.Groups[3].Value)"
if (-not $NoBump -and -not $Check -and -not $Unsigned) {
    $major = [int]$m.Groups[1].Value; $minorV = [int]$m.Groups[2].Value; $patch = [int]$m.Groups[3].Value
    if ($Minor) { $minorV++; $patch = 0 } else { $patch++ }
    $version = "$major.$minorV.$patch"
    $text = $text.Substring(0, $m.Index) + "`"version`": `"$version`"" + $text.Substring($m.Index + $m.Length)
    [IO.File]::WriteAllText($manifestPath, $text)
    "Version $version"
}

# The Firefox copy: everything but what is only for working on it here.
$left = @("tests", "web-ext-artifacts", "sign-firefox.ps1", "README.md")
$stage = Join-Path ([IO.Path]::GetTempPath()) "osn-firefox-$version"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Get-ChildItem $PSScriptRoot | Where-Object { $left -notcontains $_.Name } | Copy-Item -Destination $stage -Recurse
$stageManifest = Join-Path $stage "manifest.json"
$firefoxText = [regex]::Replace($text, ',\s*"service_worker"\s*:\s*"[^"]*"', "")
$parsed = $firefoxText | ConvertFrom-Json
if ($parsed.background.PSObject.Properties.Name -contains "service_worker" -or -not $parsed.background.scripts) {
    throw "Couldn't leave background.service_worker out of the Firefox copy's manifest"
}
[IO.File]::WriteAllText($stageManifest, $firefoxText)

$artifacts = Join-Path $PSScriptRoot "web-ext-artifacts"
$unsignedName = "send-to-on-screen-notes-$version-unsigned.xpi"
try {
    if ($Check) {
        npx --yes web-ext lint --source-dir $stage
        if ($LASTEXITCODE -ne 0) { throw "web-ext lint found errors (exit $LASTEXITCODE)" }
        return
    }
    if ($Unsigned) {
        # An .xpi is the zipped folder; web-ext names it, so the name says .xpi.
        npx --yes web-ext build `
            --source-dir $stage `
            --artifacts-dir $artifacts `
            --filename $unsignedName `
            --overwrite-dest
        if ($LASTEXITCODE -ne 0) { throw "web-ext build failed (exit $LASTEXITCODE)" }
    } else {
        npx --yes web-ext sign `
            --channel=unlisted `
            --source-dir $stage `
            --artifacts-dir $artifacts `
            --api-key $env:AMO_JWT_ISSUER `
            --api-secret $env:AMO_JWT_SECRET
        if ($LASTEXITCODE -ne 0) { throw "web-ext sign failed (exit $LASTEXITCODE)" }
    }
} finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}

if ($Unsigned) {
    $xpi = Get-Item (Join-Path $artifacts $unsignedName)
    "Unsigned: $($xpi.FullName)"
    "Developer Edition or Nightly only, with xpinstall.signatures.required set to false in about:config."
    # Only these take an unsigned add-on for good.
    $firefox = @(
        "$env:ProgramFiles\Firefox Developer Edition\firefox.exe",
        "$env:ProgramFiles\Firefox Nightly\firefox.exe"
    )
} else {
    $xpi = Get-ChildItem $artifacts -Filter "*.xpi" | Where-Object { $_.Name -notlike "*-unsigned.xpi" } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $xpi) { throw "No signed .xpi in $artifacts" }
    "Signed: $($xpi.FullName)"
    $firefox = @(
        "$env:ProgramFiles\Mozilla Firefox\firefox.exe",
        "${env:ProgramFiles(x86)}\Mozilla Firefox\firefox.exe",
        "$env:ProgramFiles\Firefox Developer Edition\firefox.exe"
    )
}
# Firefox installs an .xpi it is handed.
$firefox = $firefox | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($firefox) { Start-Process $firefox -ArgumentList "`"$($xpi.FullName)`"" } else { "Open it in Firefox to install it." }

# Renders the screenshots of the site and the README from the UI preview
# (real music, see make_preview.ps1; no account), headless: slint-viewer draws each scene
# straight to an image, no window opens.
#
# Each scene is a small component deriving from Preview that sets one state.
# AppState.still makes everything that normally fades or grows in appear as
# it looks once settled, since the image is the first frame.
#
#   tools\capture_screenshots.ps1                      # the site's images
#   tools\capture_screenshots.ps1 -Only lyrics,compact # some of them
#   tools\capture_screenshots.ps1 -Docs                # the README's images
param(
    [string[]]$Only = @(),
    [switch]$Docs
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)
Add-Type -AssemblyName System.Drawing

$W = 1340; $H = 860
$liked = 'AppState.compact-rows = true; AppState.np-speed = 1.25; AppState.navigate("liked", "liked");'
$eq = 'AppState.eq-enabled = true; AppState.eq-preset = "bass-booster"; AppState.eq-preset-label = "Bass booster";
        AppState.eq-band-0 = 6.0; AppState.eq-band-1 = 5.0; AppState.eq-band-2 = 3.0;
        AppState.eq-band-3 = 1.0; AppState.eq-band-4 = 0.0; AppState.eq-band-5 = 0.0;
        AppState.restore-scroll = 520; AppState.navigate("settings", "");'
# name, theme, state
$scenes = @(
    @("theme-dark",      "Dark",      ""),
    @("theme-light",     "Light",     ""),
    @("theme-aurora",    "Aurora",    ""),
    @("theme-evergreen", "Evergreen", ""),
    @("theme-frost",     "Frost",     ""),
    @("theme-sakura",    "Sakura",    ""),
    @("lyrics",          "Dark",      "self.lyrics-demo(); AppState.lyrics-open = true;"),
    @("lyrics-light",    "Light",     "self.lyrics-demo(); AppState.lyrics-open = true;"),
    @("compact",         "Dark",      $liked),
    @("compact-light",   "Light",     $liked),
    @("settings",        "Dark",      'AppState.restore-scroll = 0; AppState.navigate("settings", "");'),
    @("equalizer",       "Dark",      $eq),
    @("equalizer-light", "Light",     $eq)
)
# The README shows six of them, as PNG under other names.
$docsNames = @{ "theme-dark" = "home"; "theme-evergreen" = "living-theme"; "compact" = "liked-songs";
                "lyrics" = "lyrics"; "settings" = "settings"; "equalizer" = "equalizer" }

$jpeg = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq "image/jpeg" }
$quality = New-Object Drawing.Imaging.EncoderParameters 1
$quality.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), 90L
$utf8 = New-Object Text.UTF8Encoding $false
$env:SLINT_SCALE_FACTOR = "1"
$failed = 0

foreach ($s in $scenes) {
    $name, $theme, $state = $s
    if ($Docs -and -not $docsNames.ContainsKey($name)) { continue }
    if ($Only.Count -and $Only -notcontains $name) { continue }

    $scratch = "ui\preview\_scene_$($name -replace '-','_').slint"
    $png = Join-Path $env:TEMP "spotfox-$name.png"
    [IO.File]::WriteAllText((Join-Path (Get-Location) $scratch), @"
import { Preview } from "preview.slint";
import { AppState } from "../globals.slint";
export component Scene inherits Preview {
    init => {
        AppState.still = true;
        self.preview-theme("$theme");
        AppState.lyrics-open = false;
        $state
        // Pages shown before the switch replay their entrance, at once.
        AppState.nav-seq += 1;
    }
}
"@, $utf8)
    try {
        # slint-viewer prints notes on stderr; Windows PowerShell would turn them
        # into errors under "Stop", so only its exit code and the image count.
        $ErrorActionPreference = "Continue"
        $log = & slint-viewer --style fluent --size "${W}x${H}" --screenshot $png $scratch 2>&1 | Out-String
        $ErrorActionPreference = "Stop"
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $png)) { throw "slint-viewer failed:`n$log" }
        $img = [Drawing.Image]::FromFile($png)
        try {
            if ($img.Width -ne $W -or $img.Height -ne $H) { throw "$($img.Width)x$($img.Height) instead of ${W}x${H}" }
            if ($Docs) {
                $out = Join-Path (Get-Location) "docs\screenshots\$($docsNames[$name]).png"
                $img.Save($out, [Drawing.Imaging.ImageFormat]::Png)
            } else {
                $out = Join-Path (Get-Location) "site\assets\shots\$name.jpg"
                $img.Save($out, $jpeg, $quality)
            }
        } finally { $img.Dispose() }
        "$name -> $out"
    } catch {
        Write-Warning "${name}: $_"
        $failed++
    } finally {
        Remove-Item $scratch, $png -ErrorAction SilentlyContinue
    }
}
# The README's copies (GitHub doesn't get the site folder).
if (-not $Docs) {
    foreach ($name in "theme-dark", "lyrics", "compact", "theme-aurora", "equalizer") {
        $shot = "site\assets\shots\$name.jpg"
        if (Test-Path $shot) { Copy-Item $shot "assets\screenshots\$name.jpg" -Force }
    }
}
if ($failed) { exit 1 }

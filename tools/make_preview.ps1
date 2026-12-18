# Regenerates the interface preview (ui/preview/preview.slint) with real,
# popular music: albums, tracks, durations, covers and artist photos come
# from Deezer's public catalog (no account or key needed). The listener,
# "Jordan", and the names of their playlists are made up.
#
#   powershell -ExecutionPolicy Bypass -File tools\make_preview.ps1
#
# Covers are saved, resized, under ui/preview/covers/. Playlist covers are a
# mosaic of four album covers, as Spotify draws them. The lyrics screen uses
# "Amazing Grace", whose words (John Newton, 1779) are in the public domain.
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)
Add-Type -AssemblyName System.Drawing
$utf8 = New-Object Text.UTF8Encoding $false
$coversDir = Join-Path (Get-Location) "ui\preview\covers"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Api([string]$path) {
    for ($try = 1; ; $try++) {
        try {
            $r = Invoke-RestMethod "https://api.deezer.com/$path" -TimeoutSec 30
            if ($r.error) { throw "Deezer: $($r.error.message)" }
            Start-Sleep -Milliseconds 120   # well under Deezer's rate limit
            return $r
        } catch {
            if ($try -ge 4) { throw }
            Start-Sleep -Seconds (2 * $try)
        }
    }
}

# ── Images ──────────────────────────────────────────────────────────────────
$jpeg = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq "image/jpeg" }
$quality = New-Object Drawing.Imaging.EncoderParameters 1
$quality.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), 88L
$web = New-Object Net.WebClient

function Fetch-Image([string]$url) {
    $bytes = $web.DownloadData($url)
    return [Drawing.Image]::FromStream((New-Object IO.MemoryStream (, $bytes)))
}

function Save-Jpeg($bitmap, [string]$name) {
    $bitmap.Save((Join-Path $coversDir $name), $jpeg, $quality)
}

# Draws `src` into a w x h bitmap, cropped to fill it ("cover"); `top` places
# the crop window vertically (0 = top, 0.5 = center).
function Fit($src, [int]$w, [int]$h, [double]$top = 0.5) {
    $bmp = New-Object Drawing.Bitmap $w, $h
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $scale = [Math]::Max($w / $src.Width, $h / $src.Height)
    $cw = $w / $scale; $ch = $h / $scale
    $sx = ($src.Width - $cw) / 2; $sy = ($src.Height - $ch) * $top
    $g.DrawImage($src, (New-Object Drawing.RectangleF 0, 0, $w, $h), (New-Object Drawing.RectangleF $sx, $sy, $cw, $ch), [Drawing.GraphicsUnit]::Pixel)
    $g.Dispose()
    return $bmp
}

# The cover's dominant tone, darkened into a header / now-playing tint.
function Tint($img) {
    $small = Fit $img 12 12
    [double]$r = 0; [double]$gr = 0; [double]$b = 0; [double]$weight = 0
    for ($x = 0; $x -lt 12; $x++) { for ($y = 0; $y -lt 12; $y++) {
        $c = $small.GetPixel($x, $y)
        # Colorful pixels count more than greys, so the tint isn't mud.
        $sat = ([Math]::Max($c.R, [Math]::Max($c.G, $c.B)) - [Math]::Min($c.R, [Math]::Min($c.G, $c.B))) / 255.0
        $w = 0.15 + $sat
        $r += $c.R * $w; $gr += $c.G * $w; $b += $c.B * $w; $weight += $w
    } }
    $small.Dispose()
    $r /= $weight; $gr /= $weight; $b /= $weight
    # Same lightness for every tint: dark enough for white text.
    $max = [Math]::Max(1, [Math]::Max($r, [Math]::Max($gr, $b)))
    $k = 105 / $max
    return "#{0:x2}{1:x2}{2:x2}" -f [int][Math]::Min(255, $r * $k), [int][Math]::Min(255, $gr * $k), [int][Math]::Min(255, $b * $k)
}

# ── Catalog ─────────────────────────────────────────────────────────────────
# key, artist, album
$albumList = @(
    @("weeknd",    "The Weeknd",       "After Hours"),
    @("dua",       "Dua Lipa",         "Future Nostalgia"),
    @("daft",      "Daft Punk",        "Random Access Memories"),
    @("billie",    "Billie Eilish",    "HIT ME HARD AND SOFT"),
    @("am",        "Arctic Monkeys",   "AM"),
    @("tame",      "Tame Impala",      "Currents"),
    @("sza",       "SZA",              "SOS"),
    @("kendrick",  "Kendrick Lamar",   "GNX"),
    @("taylor",    "Taylor Swift",     "Midnights"),
    @("harry",     "Harry Styles",     "Harry's House"),
    @("sabrina",   "Sabrina Carpenter","Short n' Sweet"),
    @("coldplay",  "Coldplay",         "Parachutes"),
    @("fleetwood", "Fleetwood Mac",    "Rumours"),
    @("mj",        "Michael Jackson",  "Thriller"),
    @("lana",      "Lana Del Rey",     "Born To Die"),
    @("radiohead", "Radiohead",        "OK Computer"),
    @("chappell",  "Chappell Roan",    "The Rise and Fall of a Midwest Princess"),
    # (Deezer has the 1972 album as "The Complete Recordings": same cover.)
    @("aretha",    "Aretha Franklin",  "Amazing Grace: The Complete Recordings")
)

$albums = [ordered]@{}
$tint = @{}
foreach ($a in $albumList) {
    $key, $artist, $title = $a
    $q = [uri]::EscapeDataString(("$artist $title" -replace "['’:]", ""))
    $found = (Api "search/album?q=$q&limit=25").data | Where-Object { $_.artist.name -eq $artist }
    $pick = @($found | Where-Object { $_.title -eq $title }) + @($found | Where-Object { $_.title -like "$title*" }) + @($found) | Select-Object -First 1
    if (-not $pick) { throw "album not found: $artist - $title" }
    $detail = Api "album/$($pick.id)"
    $img = Fetch-Image $detail.cover_xl
    $bmp = Fit $img 400 400
    Save-Jpeg $bmp "al-$key.jpg"
    $tint[$key] = Tint $img
    $bmp.Dispose(); $img.Dispose()
    $tracks = foreach ($t in $detail.tracks.data) {
        # "The Chain (2004 Remaster)" reads "The Chain", as in the app.
        $name = $t.title -replace '\s*[\(\[-]\s*\d{4}\s+Remaster(ed)?(\s+Version)?\s*[\)\]]?$', ''
        [pscustomobject]@{ title = $name; artist = $t.artist.name; duration = [int]$t.duration; explicit = [bool]$t.explicit_lyrics; rank = [int]$t.rank; album = $key }
    }
    # Deezer dates some reissues, not the original release.
    $year = @{ mj = "1982" }[$key]
    if (-not $year) { $year = $detail.release_date.Substring(0, 4) }
    $albums[$key] = [pscustomobject]@{
        key = $key; artist = $artist; title = $title; year = $year
        tracks = @($tracks); artistId = $detail.artist.id
    }
    "album  {0,-10} {1} ({2}), {3} tracks" -f $key, $detail.title, $albums[$key].year, @($tracks).Count
}

# key, name
$artistList = @(
    @("weeknd", "The Weeknd"), @("dua", "Dua Lipa"), @("daft", "Daft Punk"), @("billie", "Billie Eilish"),
    @("am", "Arctic Monkeys"), @("tame", "Tame Impala"), @("sza", "SZA"), @("kendrick", "Kendrick Lamar"),
    @("taylor", "Taylor Swift"), @("harry", "Harry Styles"), @("sabrina", "Sabrina Carpenter"), @("coldplay", "Coldplay"),
    @("lana", "Lana Del Rey"), @("radiohead", "Radiohead"), @("chappell", "Chappell Roan"), @("aretha", "Aretha Franklin")
)
$artists = [ordered]@{}
foreach ($a in $artistList) {
    $key, $name = $a
    $info = Api "artist/$($albums[$key].artistId)"
    $img = Fetch-Image $info.picture_xl
    $bmp = Fit $img 300 300 0.3
    Save-Jpeg $bmp "ar-$key.jpg"
    $tint["ar-$key"] = Tint $img
    if ($key -eq "weeknd") {
        $banner = Fit $img 1200 500 0.25
        Save-Jpeg $banner "banner.jpg"
        $banner.Dispose()
    }
    $bmp.Dispose(); $img.Dispose()
    $artists[$key] = [pscustomobject]@{ key = $key; name = $name; id = $info.id; fans = [int]$info.nb_fan }
    "artist {0,-10} {1}" -f $key, $name
}

# The artist page (The Weeknd): top tracks and discography.
$weekndTop = (Api "artist/$($artists['weeknd'].id)/top?limit=8").data
$weekndReleases = (Api "artist/$($artists['weeknd'].id)/albums?limit=100").data
$discography = @{}
foreach ($kind in "album", "single") {
    $list = @($weekndReleases | Where-Object { $_.record_type -eq $kind -and $_.title -notmatch 'Live|Remix|Instrumental|Sped Up|Slowed' } |
        Sort-Object fans -Descending | Group-Object title | ForEach-Object { $_.Group[0] } | Select-Object -First 6)
    $discography[$kind] = foreach ($r in $list) {
        $file = "wk-$($r.id).jpg"
        $img = Fetch-Image $r.cover_xl
        $bmp = Fit $img 400 400
        Save-Jpeg $bmp $file
        $bmp.Dispose(); $img.Dispose()
        [pscustomobject]@{ title = $r.title; year = $r.release_date.Substring(0, 4); file = $file; id = $r.id }
    }
}
foreach ($t in $weekndTop) {
    $file = "wk-$($t.album.id).jpg"
    if (-not (Test-Path (Join-Path $coversDir $file))) {
        $img = Fetch-Image $t.album.cover_xl
        $bmp = Fit $img 400 400
        Save-Jpeg $bmp $file
        $bmp.Dispose(); $img.Dispose()
    }
}

# ── Playlists: name, description, albums in their mosaic ─────────────────────
$playlists = @(
    @("Electric Nights", "Synths, neon and straight lines for driving after midnight.", @("daft", "weeknd", "dua", "tame")),
    @("Slow Mornings",   "Gentle songs to start the day.",                               @("coldplay", "harry", "lana", "fleetwood")),
    @("Deep Focus",      "Long songs, few words.",                                       @("radiohead", "tame", "daft", "billie")),
    @("Southbound",      "Windows down, nowhere to be.",                                 @("fleetwood", "am", "coldplay", "chappell")),
    @("Lazy Sunday",     "",                                                             @("harry", "sza", "lana", "sabrina")),
    @("Energy Boost",    "",                                                             @("dua", "kendrick", "mj", "weeknd")),
    @("Rain & Coffee",   "",                                                             @("billie", "lana", "radiohead", "coldplay")),
    @("Light Years",     "",                                                             @("daft", "tame", "weeknd", "radiohead")),
    @("Discoveries",     "",                                                             @("chappell", "sabrina", "kendrick", "sza")),
    @("Friday Night",    "",                                                             @("sabrina", "dua", "mj", "taylor")),
    @("Running",         "",                                                             @("kendrick", "weeknd", "mj", "am")),
    @("Sleep",           "",                                                             @("lana", "billie", "coldplay", "radiohead"))
)
for ($i = 0; $i -lt $playlists.Count; $i++) {
    $mosaic = New-Object Drawing.Bitmap 400, 400
    $g = [Drawing.Graphics]::FromImage($mosaic)
    $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $keys = $playlists[$i][2]
    for ($k = 0; $k -lt 4; $k++) {
        $img = [Drawing.Image]::FromFile((Join-Path $coversDir "al-$($keys[$k]).jpg"))
        $g.DrawImage($img, ($k % 2) * 200, [Math]::Floor($k / 2) * 200, 200, 200)
        $img.Dispose()
    }
    $g.Dispose()
    Save-Jpeg $mosaic "pl-$($i + 1).jpg"
    $tint["pl-$($i + 1)"] = Tint $mosaic
    $mosaic.Dispose()
}
"playlists: $($playlists.Count) mosaics"

# ── Slint output ────────────────────────────────────────────────────────────
function S([string]$s) { '"' + $s.Replace('\', '\\').Replace('"', '\"') + '"' }
function Dur([int]$sec) { "{0}:{1:d2}" -f [Math]::Floor($sec / 60), ($sec % 60) }
function Num([long]$n) { $n.ToString("N0", [Globalization.CultureInfo]::InvariantCulture) }
function AlbumId([string]$key) { "al-$key" }

function Item([string]$id, [string]$kind, [string]$title, [string]$subtitle, [string]$file, [bool]$round = $false, [switch]$NoRound) {
    $r = if ($NoRound) { "" } else { ", round: $(if ($round) { 'true' } else { 'false' })" }
    "        { id: $(S $id), uri: $(S "demo:${kind}:$id"), kind: $(S $kind), title: $(S $title), subtitle: $(S $subtitle), cover: @image-url($(S "covers/$file")), cover-url: $(S $id)$r }"
}
function AlbumItem([string]$key) { $a = $albums[$key]; Item (AlbumId $key) "album" $a.title "$($a.year) · $($a.artist)" "al-$key.jpg" }
function ArtistItem([string]$key) { Item "ar-$key" "artist" $artists[$key].name "Artist" "ar-$key.jpg" $true }
function PlaylistItem([int]$n, [string]$subtitle) { Item "p$n" "playlist" $playlists[$n - 1][0] $subtitle "pl-$n.jpg" }

$script:trackSeq = 0
function Track($t, [int]$number, [string]$plays = "") {
    $script:trackSeq++
    $a = $albums[$t.album]
    $p = if ($plays) { "plays: $(S $plays), " } else { "" }
    "        { uri: $(S "demo:track:$($script:trackSeq)"), ${p}id: $(S "t$($script:trackSeq)"), title: $(S $t.title), artists: $(S $t.artist), artist-id: $(S "ar-$($t.album)"), album: $(S $a.title), album-id: $(S (AlbumId $t.album)), duration: $(S (Dur $t.duration)), cover: @image-url($(S "covers/al-$($t.album).jpg")), cover-url: $(S "al-$($t.album)"), explicit: $(if ($t.explicit) { 'true' } else { 'false' }), number: $number }"
}
function List([string[]]$lines) { "[`n" + ($lines -join ",`n") + "`n    ]" }

# The best-known songs of each album: its hits first, in this order, then
# the rest by Deezer's popularity rank.
$knownHits = @{
    daft = "Get Lucky", "Instant Crush", "Lose Yourself to Dance", "Giorgio by Moroder"
    weeknd = "Blinding Lights", "Save Your Tears", "In Your Eyes", "Heartless"
    dua = "Levitating", "Don't Start Now", "Physical", "Break My Heart"
    tame = "The Less I Know The Better", "Let It Happen", "Eventually"
    sza = "Kill Bill", "Snooze", "Good Days"
    billie = "BIRDS OF A FEATHER", "LUNCH", "WILDFLOWER"
    am = "Do I Wanna Know?", "R U Mine?", "Why'd You Only Call Me When You're High?"
    kendrick = "luther", "squabble up", "tv off"
    taylor = "Anti-Hero", "Lavender Haze", "Karma"
    harry = "As It Was", "Late Night Talking", "Music For a Sushi Restaurant"
    sabrina = "Espresso", "Please Please Please", "Taste"
    fleetwood = "Dreams", "Go Your Own Way", "The Chain"
    mj = "Billie Jean", "Beat It", "Thriller"
    chappell = "Pink Pony Club", "HOT TO GO!", "Casual"
    coldplay = "Yellow", "Trouble", "Shiver"
    lana = "Summertime Sadness", "Video Games", "Born To Die"
    radiohead = "Karma Police", "No Surprises", "Paranoid Android"
}
$hits = @{}
foreach ($key in $albums.Keys) {
    $ordered = @()
    foreach ($name in @($knownHits[$key])) {
        $match = $albums[$key].tracks | Where-Object { $_.title -like "$name*" -and $ordered -notcontains $_ } | Select-Object -First 1
        if ($match) { $ordered += $match } elseif ($name) { Write-Warning "$key has no ""$name""" }
    }
    $hits[$key] = @($ordered) + @($albums[$key].tracks | Sort-Object rank -Descending | Where-Object { $ordered -notcontains $_ })
}
function Hit([string]$key, [int]$n) { $hits[$key][$n] }

# The open playlist / Liked Songs: popular songs, a few from each album.
$mixOrder = "daft", "weeknd", "dua", "tame", "sza", "billie", "am", "kendrick", "taylor", "harry", "sabrina", "fleetwood", "mj", "chappell", "coldplay", "lana", "radiohead"
$collection = @()
for ($round = 0; $collection.Count -lt 40; $round++) {
    foreach ($key in $mixOrder) { if ($collection.Count -lt 40) { $collection += Hit $key $round } }
}
$getLucky = $albums["daft"].tracks | Where-Object { $_.title -like "Get Lucky*" } | Select-Object -First 1
$grace = $albums["aretha"].tracks | Where-Object { $_.title -like "Amazing Grace*" } | Sort-Object duration -Descending | Select-Object -First 1
if (-not $getLucky -or -not $grace) { throw "Get Lucky or Amazing Grace missing" }

$o = New-Object Text.StringBuilder
function W([string]$s) { [void]$o.AppendLine($s) }

W "// Interface preview with real, popular music (no account needed)."
W "// Run:  slint-viewer --style fluent --auto-reload ui/preview/preview.slint"
W "// Generated by tools/make_preview.ps1 from Deezer's public catalog: albums,"
W "// tracks and covers are real; the listener and their playlists are made up."
W "// Lyrics: ""Amazing Grace"" (John Newton, 1779), in the public domain."
W ""
W 'import { AppWindow, AppState, AppTheme } from "../app.slint";'
W 'import { PreviewLogic } from "logic.slint";'
W ""
W "export component Preview inherits AppWindow {"
W "    logic := PreviewLogic { }"
W ""
W "    // For scratch scenes: apply a theme right away (screenshots render a single frame)."
W "    public function preview-theme(name: string) {"
W "        AppState.current-theme = name;"
W "        logic.apply-theme(name);"
W "    }"
W ""
W "    // The lyrics screen plays a song whose words are in the public domain."
W "    public function lyrics-demo() {"
W "        AppState.np-title = $(S 'Amazing Grace');"
W "        AppState.np-artists = $(S $grace.artist);"
W "        AppState.np-artist-id = $(S 'ar-aretha');"
W "        AppState.np-album-id = $(S 'al-aretha');"
W "        AppState.np-cover = @image-url($(S 'covers/al-aretha.jpg'));"
W "        AppState.np-color = $($tint['aretha']);"
W "        AppState.np-position = 112000;"
# (10:45 on the 1972 album; the complete recordings run longer.)
W "        AppState.np-duration = 645000;"
W "        AppState.np-liked = true;"
W "    }"
W ""
W "    init => {"
W '        AppState.page = "home";'
W '        AppState.user-name = "Jordan";'
W '        AppState.account-plan = "Premium";'
W '        AppState.greeting = "Good evening";'
W '        AppState.version = "0.1.0 (preview)";'
W '        AppState.device-name = "Spotfox (preview)";'
W "        AppState.liked-count = 1284;"
W "        AppState.home-loading = false;"
W "        AppState.playlists = $(List (1..12 | ForEach-Object { PlaylistItem $_ 'Playlist · Jordan' }) | ForEach-Object { $_ -replace ', round: false', '' });"
W "        AppState.my-playlists = AppState.playlists;"
W "        AppState.home-shortcuts = $(List (1..8 | ForEach-Object { PlaylistItem $_ 'By Jordan' }));"
W "        AppState.home-recent = $(List @((AlbumItem 'weeknd'), (PlaylistItem 4 'By Jordan'), (AlbumItem 'billie'), (AlbumItem 'daft'), (PlaylistItem 9 'By Jordan'), (AlbumItem 'sza'), (AlbumItem 'tame'), (AlbumItem 'chappell')));"
W '        AppState.home-mixes-1-title = "Your Artist Mixes";'
$artistMixes = @(@("daft", "Tame Impala, The Weeknd and Dua Lipa"), @("weeknd", "Dua Lipa, SZA and more"), @("billie", "Lana Del Rey, Chappell Roan and more"),
    @("tame", "Daft Punk, Arctic Monkeys and more"), @("sza", "Kendrick Lamar, The Weeknd and more"), @("am", "Radiohead, Tame Impala and more"), @("dua", "Sabrina Carpenter, Harry Styles and more"))
W "        AppState.home-mixes-1 = $(List ($artistMixes | ForEach-Object { Item "mix-$($_[0])" 'playlist' "$($artists[$_[0]].name) Mix" $_[1] "ar-$($_[0]).jpg" }));"
W '        AppState.home-mixes-2-title = "Your Genre Mixes";'
$genreMixes = @(@("Pop Mix", "Dua Lipa, Sabrina Carpenter and more", "sabrina"), @("Indie Mix", "Arctic Monkeys, Tame Impala and more", "am"), @("Hip-Hop Mix", "Kendrick Lamar, SZA and more", "kendrick"),
    @("Electronic Mix", "Daft Punk, The Weeknd and more", "daft"), @("R&B Mix", "SZA, The Weeknd and more", "sza"), @("Rock Mix", "Radiohead, Fleetwood Mac and more", "radiohead"))
W "        AppState.home-mixes-2 = $(List ($genreMixes | ForEach-Object { Item "gmix-$($_[2])" 'playlist' $_[0] $_[1] "al-$($_[2]).jpg" }));"
$homeArtists = "weeknd", "dua", "daft", "billie", "am", "tame", "sza", "kendrick"
W "        AppState.home-artists = $(List ($homeArtists | ForEach-Object { ArtistItem $_ }));"
$n = 0
W "        AppState.home-tracks = $(List (@((Hit 'weeknd' 0), (Hit 'sabrina' 0), (Hit 'billie' 0), (Hit 'kendrick' 0), (Hit 'chappell' 0)) | ForEach-Object { $n++; Track $_ $n }));"
W "        AppState.home-playlists = $(List (1..12 | ForEach-Object { PlaylistItem $_ 'By Jordan' }));"
$library = @("        { id: ""liked"", uri: ""demo:collection"", kind: ""liked"", title: ""Liked Songs"", subtitle: ""1,284 songs"", cover: @image-url(""""), cover-url: """", round: false }") +
    (1..12 | ForEach-Object { PlaylistItem $_ 'By Jordan' }) + ("weeknd", "billie", "daft", "sza", "tame", "chappell" | ForEach-Object { AlbumItem $_ }) +
    ("weeknd", "daft", "billie", "sza", "tame", "kendrick" | ForEach-Object { ArtistItem $_ })
W "        AppState.library-items = $(List $library);"
$n = 0
W "        AppState.search-tracks = $(List (@((Hit 'daft' 0), (Hit 'daft' 1), (Hit 'daft' 2), (Hit 'daft' 3), (Hit 'daft' 4), (Hit 'daft' 5)) | ForEach-Object { $n++; Track $_ $n }));"
W "        AppState.search-top = $(List @(ArtistItem 'daft'));"
W "        AppState.search-more-tracks = true;"
W "        AppState.search-more-albums = true;"
W '        AppState.recent-searches = ["daft punk", "after hours", "sza", "tame impala"];'
W "        AppState.search-artists = $(List ("daft", "tame", "weeknd", "dua", "am", "kendrick" | ForEach-Object { ArtistItem $_ }));"
W "        AppState.search-albums = $(List ("daft", "tame", "weeknd", "am", "radiohead", "mj" | ForEach-Object { AlbumItem $_ }));"
W "        AppState.search-playlists = $(List (3..8 | ForEach-Object { PlaylistItem $_ 'By Jordan' }));"
$total = ($collection | Measure-Object duration -Sum).Sum
W '        AppState.coll-kind = "Playlist";'
W "        AppState.coll-title = $(S $playlists[0][0]);"
W "        AppState.coll-subtitle = $(S $playlists[0][1]);"
W "        AppState.coll-meta = $(S ("Jordan · 40 songs, {0} hr {1} min" -f [Math]::Floor($total / 3600), [Math]::Floor(($total % 3600) / 60)));"
W '        AppState.coll-uri = "demo:playlist:p1";'
W '        AppState.coll-id = "p1";'
W '        AppState.coll-cover = @image-url("covers/pl-1.jpg");'
W "        AppState.coll-color = $($tint['pl-1']);"
$n = 0
W "        AppState.coll-tracks = $(List ($collection | ForEach-Object { $n++; Track $_ $n (Num ([long]$_.rank * 1900 + 1234567)) }));"
W "        AppState.artist-name = $(S 'The Weeknd');"
W "        AppState.artist-meta = $(S ('{0} monthly listeners · {1} followers' -f (Num 104829117), (Num ([long]$artists['weeknd'].fans * 4))));"
W '        AppState.artist-uri = "demo:artist:ar-weeknd";'
W '        AppState.artist-image = @image-url("covers/banner.jpg");'
W "        AppState.artist-color = $($tint['ar-weeknd']);"
$n = 0
$top = foreach ($t in $weekndTop) {
    $n++; $script:trackSeq++
    "        { uri: $(S "demo:track:$($script:trackSeq)"), plays: $(S (Num ([long]$t.rank * 4200 + 98765))), id: $(S "t$($script:trackSeq)"), title: $(S $t.title), artists: $(S $t.artist.name), artist-id: ""ar-weeknd"", album: $(S $t.album.title), album-id: $(S "wk-$($t.album.id)"), duration: $(S (Dur $t.duration)), cover: @image-url($(S "covers/wk-$($t.album.id).jpg")), cover-url: $(S "wk-$($t.album.id)"), explicit: $(if ($t.explicit_lyrics) { 'true' } else { 'false' }), number: $n }"
}
W "        AppState.artist-tracks = $(List $top);"
W "        AppState.artist-related = $(List ("dua", "sza", "daft", "kendrick", "tame", "billie", "taylor" | ForEach-Object { ArtistItem $_ }));"
W "        AppState.artist-bio = $(S 'The Weeknd is the stage name of Abel Tesfaye, a singer, songwriter and producer from Toronto. He first drew attention in 2011 with a run of free mixtapes, then reached a worldwide audience with Beauty Behind the Madness and Starboy. After Hours, released in 2020, gave him "Blinding Lights", one of the most-streamed songs of all time, and he headlined the Super Bowl halftime show the following year.');"
W "        AppState.artist-albums = $(List ($discography['album'] | Select-Object -First 5 | ForEach-Object { Item "wk-$($_.id)" 'album' $_.title "$($_.year) · Album" $_.file }));"
W "        AppState.artist-singles = $(List ($discography['single'] | ForEach-Object { Item "wk-$($_.id)" 'album' $_.title "$($_.year) · Single" $_.file }));"
W "        AppState.queue-now = $(List @(Track $getLucky 1 '697'));"
$n = 0
W "        AppState.queue-next = $(List (@((Hit 'tame' 0), (Hit 'dua' 0), (Hit 'weeknd' 1), (Hit 'daft' 1), (Hit 'sza' 0), (Hit 'am' 0), (Hit 'harry' 0), (Hit 'fleetwood' 0)) | ForEach-Object { $n++; Track $_ $n }));"
W "        AppState.np-has-track = true;"
W '        AppState.np-title = "Get Lucky";'
W '        AppState.np-artists = "Daft Punk, Pharrell Williams, Nile Rodgers";'
W '        AppState.np-artist-id = "ar-daft";'
W '        AppState.np-album-id = "al-daft";'
W "        AppState.np-uri = $(S "demo:track:$(($collection.IndexOf($getLucky)) + 1)");"
W '        AppState.np-context-uri = "demo:playlist:p1";'
W '        AppState.np-cover = @image-url("covers/al-daft.jpg");'
W "        AppState.np-color = $($tint['daft']);"
W "        AppState.np-playing = true;"
W "        AppState.np-position = 83000;"
W "        AppState.np-duration = $($getLucky.duration * 1000);"
W "        AppState.np-volume = 0.84;"
W "        AppState.np-liked = true;"
W "        AppState.lyrics-open = false;"
W "        AppState.lyrics-loading = false;"
W "        AppState.lyrics-available = true;"
W "        AppState.lyrics-synced = true;"
W '        AppState.lyrics-source = "Spotify";'
W "        AppState.lyrics-active = 5;"
$verses = @(
    "Amazing grace, how sweet the sound", "That saved a wretch like me", "I once was lost, but now am found", "Was blind, but now I see", "",
    "'Twas grace that taught my heart to fear, and grace my fears relieved", "How precious did that grace appear", "The hour I first believed", "",
    "Through many dangers, toils and snares", "I have already come", "'Tis grace hath brought me safe thus far", "And grace will lead me home", "",
    "When we've been there ten thousand years", "Bright shining as the sun", "We've no less days to sing God's praise", "Than when we'd first begun")
$at = 48000
$lines = foreach ($v in $verses) {
    $len = if ($v) { 6500 } else { 4000 }
    "            { text: $(S $v), start-ms: $at, end-ms: $($at + $len) }"
    $at += $len
}
W "        AppState.lyrics-lines = [`n$($lines -join ",`n")`n        ];"
# Themes: kept as they are in the current file.
$current = [IO.File]::ReadAllText((Join-Path (Get-Location) "ui\preview\preview.slint"), $utf8)
$themes = [regex]::Match($current, '(?s)        AppState\.themes = \[.*?\];').Value
if (-not $themes) { throw "themes block not found in preview.slint" }
W $themes
W '        AppState.current-theme = "Dark";'
W '        AppState.search-query = "";'
W "    }"
W "}"
[IO.File]::WriteAllText((Join-Path (Get-Location) "ui\preview\preview.slint"), $o.ToString(), $utf8)

# The collection header in logic.slint (album page, second playlist).
$logic = Join-Path (Get-Location) "ui\preview\logic.slint"
$l = [IO.File]::ReadAllText($logic, $utf8)
$ram = $albums["daft"]; $ramTotal = ($ram.tracks | Measure-Object duration -Sum).Sum
$l = [regex]::Replace($l, '(?s)(AppState\.coll-title = )"[^"]*"(;\s*AppState\.coll-subtitle = )"[^"]*"(;\s*AppState\.coll-description = AppState\.coll-subtitle;\s*AppState\.coll-owned = true;\s*AppState\.coll-can-save = false;\s*AppState\.coll-meta = )"[^"]*"(;\s*AppState\.coll-liked-tile = false;\s*AppState\.coll-cover = )@image-url\("[^"]*"\)(;\s*AppState\.coll-color = )#[0-9a-f]+',
    "`$1$(S $playlists[0][0])`$2$(S $playlists[0][1])`$3$(S ("Jordan · 40 songs, {0} hr {1} min" -f [Math]::Floor($total / 3600), [Math]::Floor(($total % 3600) / 60)))`$4@image-url(""covers/pl-1.jpg"")`$5$($tint['pl-1'])")
$l = [regex]::Replace($l, '(?s)(AppState\.coll-title = )"[^"]*"(;\s*AppState\.coll-owned = false;\s*AppState\.coll-can-save = true;\s*AppState\.coll-saved = false;\s*AppState\.coll-subtitle = "";\s*AppState\.coll-meta = )"[^"]*"(;\s*AppState\.coll-liked-tile = false;\s*AppState\.coll-cover = )@image-url\("[^"]*"\)(;\s*AppState\.coll-color = )#[0-9a-f]+',
    "`$1$(S $ram.title)`$2$(S ("Daft Punk · {0} · {1} songs, {2} min" -f $ram.year, $ram.tracks.Count, [Math]::Round($ramTotal / 60)))`$3@image-url(""covers/al-daft.jpg"")`$4$($tint['daft'])")
$l = [regex]::Replace($l, '(?s)(AppState\.coll-title = )"Slow Mornings"(;\s*AppState\.coll-subtitle = )"[^"]*"(.*?AppState\.coll-cover = )@image-url\("[^"]*"\)(;\s*AppState\.coll-color = )#[0-9a-f]+',
    "`$1""Slow Mornings""`$2$(S $playlists[1][1])`$3@image-url(""covers/pl-2.jpg"")`$4$($tint['pl-2'])")
[IO.File]::WriteAllText($logic, $l, $utf8)

# The made-up covers are no longer used.
Get-ChildItem $coversDir -Filter *.svg | Remove-Item
"preview.slint written: $($o.Length) characters; covers: $((Get-ChildItem $coversDir).Count)"

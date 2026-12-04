# Generates deterministic v1.2.4 C# compatibility golden fixtures directly from bin\mdm.exe
# so Rust parity tests verify byte-identical interop with real C# DataContractJsonSerializer & crypto outputs.
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$mdmExe = Join-Path $repo 'bin\mdm.exe'
if (-not (Test-Path -LiteralPath $mdmExe)) {
    throw "Compiled C# v1.2.4 bin\mdm.exe not found at $mdmExe — run .\build.ps1 first."
}

$fixtureRoot = Join-Path $repo 'tests\fixtures\v1_2_4_compat'
foreach ($sub in @('vault', 'config', 'downloads', 'wire')) {
    New-Item -ItemType Directory -Force -Path (Join-Path $fixtureRoot $sub) | Out-Null
}

# Load compiled v1.2.4 C# assembly to exercise exact production classes/methods
$asm = [System.Reflection.Assembly]::LoadFrom($mdmExe)
$flagsAny = [System.Reflection.BindingFlags]'Public,NonPublic,Static,Instance'

$tSafety  = $asm.GetType('ShihabMehediShared.ShihabProcessAndPathSafety')
$tConfig  = $asm.GetType('ShihabMehediIDM.MehediAppConfiguration')
$tDb      = $asm.GetType('ShihabMehediIDM.ShihabDownloadDatabase')
$tItem    = $asm.GetType('ShihabMehediIDM.ShihabDownloadItem')
$tSeg     = $asm.GetType('ShihabMehediIDM.MehediSegmentChunk')
$tStore   = $asm.GetType('ShihabMehediIDM.ShihabStateStore')
$tReply   = $asm.GetType('ShihabMehediIDM.MehediBridgeStatusReply')
$tLogin   = $asm.GetType('ShihabMehediIDM.ShihabSiteLoginCredential')
$tPaired  = $asm.GetType('ShihabMehediIDM.ShihabPairedRemoteDevice')
$tQuota   = $asm.GetType('ShihabMehediIDM.ShihabQuotaBucketEntry')
$tRss     = $asm.GetType('ShihabMehediIDM.ShihabRssFeedConfig')

Add-Type -AssemblyName System.Runtime.Serialization

function Serialize-Dcjs($obj) {
    $ser = New-Object System.Runtime.Serialization.Json.DataContractJsonSerializer($obj.GetType())
    $ms = New-Object System.IO.MemoryStream
    try {
        $ser.WriteObject($ms, $obj)
        return [System.Text.Encoding]::UTF8.GetString($ms.ToArray())
    } finally { $ms.Dispose() }
}

function Sha256-Bytes([byte[]]$b) {
    $s = [System.Security.Cryptography.SHA256]::Create()
    try { return ,$s.ComputeHash($b) } finally { $s.Dispose() }
}

function Hmac256-Bytes([byte[]]$key, [byte[]]$data) {
    $h = New-Object System.Security.Cryptography.HMACSHA256(,$key)
    try { return ,$h.ComputeHash($data) } finally { $h.Dispose() }
}

function AesCbc-Encrypt([byte[]]$key, [byte[]]$iv, [byte[]]$plain, [System.Security.Cryptography.PaddingMode]$pad = [System.Security.Cryptography.PaddingMode]::PKCS7) {
    $aes = [System.Security.Cryptography.Aes]::Create()
    try {
        $aes.KeySize = $key.Length * 8
        $aes.Mode = [System.Security.Cryptography.CipherMode]::CBC
        $aes.Padding = $pad
        $aes.Key = $key
        $aes.IV = $iv
        $enc = $aes.CreateEncryptor()
        try { return ,$enc.TransformFinalBlock($plain, 0, $plain.Length) } finally { $enc.Dispose() }
    } finally { $aes.Dispose() }
}

# ---------------------------------------------------------------------------
# 1. SUITE A: Deterministic Vault Cryptographic Vectors (aes3:, aes2:, dpapi:)
# ---------------------------------------------------------------------------
$seedUser = 'TestUser'
$seedMachine = 'WIN11-TESTHOST1'
$seedLocalAppData = 'C:\Users\TestUser\AppData\Local'
$entropy = [System.Text.Encoding]::UTF8.GetBytes('MHS.DownloadManager.ShihabSecretsVault.v2')
$masterKey = [byte[]]@(0..31 | ForEach-Object { [byte](($_ * 7 + 13) -band 0xFF) })
$fixedIv   = [byte[]]@(0..15 | ForEach-Object { [byte](($_ * 11 + 5) -band 0xFF) })

$aes3EncKey = Hmac256-Bytes $masterKey ([System.Text.Encoding]::UTF8.GetBytes('enc'))
$aes3MacKey = Hmac256-Bytes $masterKey ([System.Text.Encoding]::UTF8.GetBytes('mac'))
$aes2Key    = Sha256-Bytes ([System.Text.Encoding]::UTF8.GetBytes("$seedUser|$seedMachine|$seedLocalAppData|MHS_VAULT_V3"))
$dpapi1Key  = Sha256-Bytes ([System.Text.Encoding]::UTF8.GetBytes("$seedUser|$seedMachine|$seedLocalAppData|MHS_VAULT_KEY"))
$dpapi1Iv   = [byte[]]((Sha256-Bytes $entropy)[0..15])

$plainSamples = @(
    @{ name = 'ascii';        plain = 'my-secret-token-12345' },
    @{ name = 'one_byte';     plain = 'A' },
    @{ name = 'block_16';     plain = '0123456789abcdef' },
    @{ name = 'unicode_bn';   plain = "Shihab-$([char]0x09AC)$([char]0x09BE)$([char]0x0982)$([char]0x09B2)$([char]0x09BE)-Pass!" },
    @{ name = 'prefix_trick'; plain = 'dpapi2:raw_user_password' }
)

$vectors = @()
foreach ($s in $plainSamples) {
    $pb = [System.Text.Encoding]::UTF8.GetBytes($s.plain)
    # aes3:
    $ct3 = AesCbc-Encrypt $aes3EncKey $fixedIv $pb
    $ivCt3 = New-Object byte[] ($fixedIv.Length + $ct3.Length)
    [Buffer]::BlockCopy($fixedIv, 0, $ivCt3, 0, $fixedIv.Length)
    [Buffer]::BlockCopy($ct3, 0, $ivCt3, $fixedIv.Length, $ct3.Length)
    $mac3 = Hmac256-Bytes $aes3MacKey $ivCt3
    $env3 = New-Object byte[] ($mac3.Length + $ivCt3.Length)
    [Buffer]::BlockCopy($mac3, 0, $env3, 0, $mac3.Length)
    [Buffer]::BlockCopy($ivCt3, 0, $env3, $mac3.Length, $ivCt3.Length)

    # aes2:
    $ct2 = AesCbc-Encrypt $aes2Key $fixedIv $pb
    $ivCt2 = New-Object byte[] ($fixedIv.Length + $ct2.Length)
    [Buffer]::BlockCopy($fixedIv, 0, $ivCt2, 0, $fixedIv.Length)
    [Buffer]::BlockCopy($ct2, 0, $ivCt2, $fixedIv.Length, $ct2.Length)
    $mac2 = Hmac256-Bytes $aes2Key $ivCt2
    $env2 = New-Object byte[] ($mac2.Length + $ivCt2.Length)
    [Buffer]::BlockCopy($mac2, 0, $env2, 0, $mac2.Length)
    [Buffer]::BlockCopy($ivCt2, 0, $env2, $mac2.Length, $ivCt2.Length)

    # dpapi: (legacy v1 static-IV AES-256-CBC)
    $ct1 = AesCbc-Encrypt $dpapi1Key $dpapi1Iv $pb

    $vectors += [ordered]@{
        name   = $s.name
        plain  = $s.plain
        aes3   = 'aes3:' + [Convert]::ToBase64String($env3)
        aes2   = 'aes2:' + [Convert]::ToBase64String($env2)
        dpapi1 = 'dpapi:' + [Convert]::ToBase64String($ct1)
    }
}

$vaultJson = [ordered]@{
    seedUser         = $seedUser
    seedMachine      = $seedMachine
    seedLocalAppData = $seedLocalAppData
    vaultEntropy     = 'MHS.DownloadManager.ShihabSecretsVault.v2'
    vaultKeyBase64   = [Convert]::ToBase64String($masterKey)
    vectors          = $vectors
} | ConvertTo-Json -Depth 6
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'vault\vault_deterministic_vectors.json'), $vaultJson, (New-Object System.Text.UTF8Encoding($false)))

# ---------------------------------------------------------------------------
# 2. SUITE B: Real DCJS shihab_config.json Goldens (full, BOM, minimal, corrupt)
# ---------------------------------------------------------------------------
$createDefaultCfg = $tConfig.GetMethod('CreateShihabDefault', $flagsAny)
$cfg = $createDefaultCfg.Invoke($null, @('C:\Users\TestUser\AppData\Local\ShihabMehediIDM'))
$cfg.MehediProxyPassword = $vectors[0].aes3
$cfg.ShihabLocalBridgeToken = $vectors[2].aes2
$cfg.ShihabCustomBrowserPaths = $null
$cfg.ShihabSavedArchivePasswords = $null
$cfg.ShihabRemotePairingCode = '48291037'
$cfg.ShihabRemotePairingExpiresUtc = '2026-12-31T23:59:59.1234567Z'
$cfg.ShihabLastUpdateCheckUtc = '2026-12-01T12:00:00.0000000Z'

$login = [Activator]::CreateInstance($tLogin)
$login.ShihabServerPattern = 'https://files.example.com/*'
$login.MehediUserName = 'alice'
$login.ShihabPassword = $vectors[3].dpapi1
$cfg.ShihabSiteLogins.Add($login)

$paired = [Activator]::CreateInstance($tPaired)
$paired.ShihabDeviceId = 'dev-golden-01'
$paired.MehediDeviceName = 'Pixel 9 Pro'
$paired.ShihabTokenHash = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
$paired.MehediPairedDate = '2026-11-28 14:30:00'
$paired.ShihabLastSeenIp = '192.168.1.55'
$cfg.ShihabPairedRemoteDevices.Add($paired)

$qb = [Activator]::CreateInstance($tQuota)
$qb.ShihabHourEpoch = 499000
$qb.MehediBytesDownloaded = 104857600
$cfg.ShihabQuotaHistory.Add($qb)

$rss = [Activator]::CreateInstance($tRss)
$rss.ShihabFeedUrl = 'https://feeds.example.com/releases.xml'
$rss.MehediFilterPattern = '*1080p*'
$cfg.ShihabRssFeeds.Add($rss)

$cfgJson = Serialize-Dcjs $cfg
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'config\shihab_config_full_v124.json'), $cfgJson, (New-Object System.Text.UTF8Encoding($false)))
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'config\shihab_config_bom_v124.json'), $cfgJson, (New-Object System.Text.UTF8Encoding($true)))
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'config\shihab_config_minimal_v110.json'), '{}', (New-Object System.Text.UTF8Encoding($false)))
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'config\shihab_config_corrupt.json'), '{"ShihabDarkMode": true, "truncated', (New-Object System.Text.UTF8Encoding($false)))

# ---------------------------------------------------------------------------
# 3. SUITE C: Real DCJS mehedi_downloads.json + .mhs.part + .ef2 Goldens
# ---------------------------------------------------------------------------
$db = [Activator]::CreateInstance($tDb)

# Item 1: Active multi-segment HTTP download (status 2 -> must normalize to 3 Paused on load)
$it1 = [Activator]::CreateInstance($tItem)
$it1.ShihabId = '11111111111111111111111111111111'
$it1.MehediUrl = 'https://cdn.example.com/releases/sample.bin'
$it1.ShihabFileName = 'sample.bin'
$it1.MehediSaveDirectory = 'C:\Users\TestUser\Downloads'
$it1.ShihabTotalBytes = 262144
$it1.MehediDownloadedBytes = 131072
$it1.ShihabResumeSupported = $true
$it1.MehediStatusCode = 2
$it1.ShihabStatusText = 'Downloading'
$it1.ShihabETag = '"abc123strong"'
$it1.ShihabETagHost = 'cdn.example.com'
$it1.MehediAuthPassword = $vectors[0].aes3
$it1.ShihabCookies = $vectors[1].aes2
$it1.ShihabArchivePassword = $vectors[2].dpapi1
$it1.ShihabPostBody = $vectors[3].aes3
$it1.ShihabPartFilePath = 'sample.bin.mhs.part'
for ($sIdx = 0; $sIdx -lt 4; $sIdx++) {
    $seg = [Activator]::CreateInstance($tSeg)
    $seg.ShihabSegmentIndex = $sIdx
    $seg.MehediStartByte = $sIdx * 65536
    $seg.ShihabEndByte = ($sIdx + 1) * 65536 - 1
    $seg.MehediDownloadedBytes = 32768
    $seg.ShihabSegmentState = 'Paused'
    $seg.MehediPartFilePath = ''
    $it1.MehediSegments.Add($seg)
}
$db.ShihabItems.Add($it1)

# Item 2: Private/Incognito item (status 1 Connecting -> normalizes to 3; explicit null segments)
$it2 = [Activator]::CreateInstance($tItem)
$it2.ShihabId = '22222222222222222222222222222222'
$it2.MehediUrl = 'https://private.example.com/video.mp4'
$it2.ShihabFileName = 'video.mp4'
$it2.MehediStatusCode = 1
$it2.ShihabStatusText = 'Connecting'
$it2.ShihabIsPrivateIncognito = $true
$it2.ShihabAuthUser = 'secretuser'
$it2.MehediAuthPassword = $vectors[0].aes3
$it2.ShihabCookies = $vectors[0].aes3
$it2.ShihabPostBody = $vectors[0].aes3
$it2.MehediSegments = $null
$it2.ShihabSelectedTorrentFiles = $null
$db.ShihabItems.Add($it2)

# Item 3: Completed BitTorrent item (status 5 stays 5)
$it3 = [Activator]::CreateInstance($tItem)
$it3.ShihabId = '33333333333333333333333333333333'
$it3.MehediUrl = 'magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu'
$it3.ShihabFileName = 'Ubuntu'
$it3.MehediStatusCode = 5
$it3.ShihabStatusText = 'Completed'
$it3.ShihabIsTorrent = $true
$it3.ShihabTorrentMagnetOrPath = $it3.MehediUrl
$it3.ShihabSelectedTorrentFiles.Add(0)
$it3.ShihabSelectedTorrentFiles.Add(2)
$it3.ShihabTorrentUploadedBytes = 52428800
$db.ShihabItems.Add($it3)

# Item 4: Rebuilding item (status 4 -> normalizes to 3)
$it4 = [Activator]::CreateInstance($tItem)
$it4.ShihabId = '44444444444444444444444444444444'
$it4.MehediUrl = 'https://video.example.com/master.m3u8'
$it4.ShihabFileName = 'stream.mp4'
$it4.MehediStatusCode = 4
$it4.MehediIsHlsStream = $true
$it4.MehediAudioCompanionUrl = 'https://video.example.com/audio.m4a'
$db.ShihabItems.Add($it4)

$dbJson = Serialize-Dcjs $db
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'downloads\mehedi_downloads_full_v124.json'), $dbJson, (New-Object System.Text.UTF8Encoding($false)))

# Sample 256 KiB binary + partially written .mhs.part (first 32 KiB of each 64 KiB segment filled)
$fullBytes = New-Object byte[] 262144
for ($i = 0; $i -lt $fullBytes.Length; $i++) { $fullBytes[$i] = [byte](($i * 31 + 17) -band 0xFF) }
$partBytes = New-Object byte[] 262144
for ($sIdx = 0; $sIdx -lt 4; $sIdx++) {
    [Buffer]::BlockCopy($fullBytes, $sIdx * 65536, $partBytes, $sIdx * 65536, 32768)
}
[System.IO.File]::WriteAllBytes((Join-Path $fixtureRoot 'downloads\sample.bin.expected'), $fullBytes)
[System.IO.File]::WriteAllBytes((Join-Path $fixtureRoot 'downloads\sample.bin.mhs.part'), $partBytes)

# EF2 golden sample (with UTF-8 BOM + mixed blocks + forbidden schemes)
$ef2Text = @"
<
https://cdn.example.com/archive.zip
referer: https://example.com/downloads
cookie: session=abc123
User-Agent: MHS-Test/1.2.4
>
<
magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Test
>
<
file:///C:/Windows/System32/calc.exe
>
<
javascript:alert(1)
>
"@
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'downloads\export_sample.ef2'), $ef2Text, (New-Object System.Text.UTF8Encoding($true)))

# ---------------------------------------------------------------------------
# 4. SUITE D: Wire Compatibility Goldens (Chromium Ext ID, Bridge Ping, CNL2)
# ---------------------------------------------------------------------------
$fnExtId = $tSafety.GetMethod('ComputeChromiumUnpackedExtensionId', $flagsAny)
$extPaths = @(
    'C:\Program Files (x86)\MHS Download Manager\extension',
    'C:\Program Files\MHS Download Manager\extension',
    'c:\users\alice\mdm\extension\',
    'D:\xampp\htdocs\REA\ShihabMehediIDM\extension'
)
$extIdGoldens = @()
foreach ($ep in $extPaths) {
    $extIdGoldens += [ordered]@{
        input = $ep
        extId = $fnExtId.Invoke($null, @($ep))
    }
}
[System.IO.File]::WriteAllText(
    (Join-Path $fixtureRoot 'wire\extension_id_goldens.json'),
    ($extIdGoldens | ConvertTo-Json -Depth 4),
    (New-Object System.Text.UTF8Encoding($false))
)

$pingReply = [Activator]::CreateInstance($tReply)
$pingReply.ShihabOk = $true
$pingReply.MehediAppName = 'MHS Download Manager'
$pingReply.ShihabVersion = '1.2.4'
$pingReply.MehediIntegrationEnabled = $true
$pingReply.ShihabShowVideoPanel = $true
$pingReply.MehediMinVideoSizeKb = 300
$pingReply.MehediPreventKey = 'Alt'
$pingReply.ShihabForceKey = 'Ins'
$pingReply.MehediMessage = 'MHS Download Manager Bridge Ready'
[System.IO.File]::WriteAllText(
    (Join-Path $fixtureRoot 'wire\bridge_ping_golden.json'),
    (Serialize-Dcjs $pingReply),
    (New-Object System.Text.UTF8Encoding($false))
)

# CNL2 AES-128-CBC (IV=Key) zero-padded & PKCS#7 vectors
$cnlKeyHex = '0123456789abcdef0123456789abcdef'
$cnlKeyBytes = [byte[]]@(for ($i = 0; $i -lt 32; $i += 2) { [Convert]::ToByte($cnlKeyHex.Substring($i, 2), 16) })
$cnlPlainStr = "https://cdn.example.com/file1.zip`r`nhttps://cdn.example.com/file2.zip"
$cnlPlainBytes = [System.Text.Encoding]::UTF8.GetBytes($cnlPlainStr)
$zeroPadLen = [math]::Ceiling($cnlPlainBytes.Length / 16.0) * 16
$cnlZeroBuf = New-Object byte[] $zeroPadLen
[Buffer]::BlockCopy($cnlPlainBytes, 0, $cnlZeroBuf, 0, $cnlPlainBytes.Length)
$cnlZeroCt = AesCbc-Encrypt $cnlKeyBytes $cnlKeyBytes $cnlZeroBuf ([System.Security.Cryptography.PaddingMode]::None)
$cnlPkcsCt = AesCbc-Encrypt $cnlKeyBytes $cnlKeyBytes $cnlPlainBytes ([System.Security.Cryptography.PaddingMode]::PKCS7)
$cnlJson = [ordered]@{
    jk              = "function f(){ return '$cnlKeyHex'; }"
    keyHex          = $cnlKeyHex
    expectedPlain   = $cnlPlainStr
    cryptedZeroPad  = [Convert]::ToBase64String($cnlZeroCt).Replace('+', ' ').TrimEnd('=')
    cryptedPkcs7    = [Convert]::ToBase64String($cnlPkcsCt)
} | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $fixtureRoot 'wire\cnl2_vectors.json'), $cnlJson, (New-Object System.Text.UTF8Encoding($false)))

Write-Output "Generated v1.2.4 C# golden fixtures successfully under: $fixtureRoot"
Get-ChildItem -LiteralPath $fixtureRoot -Recurse -File | ForEach-Object {
    "{0,9:N0} B | {1}" -f $_.Length, $_.FullName.Substring($fixtureRoot.Length + 1)
}

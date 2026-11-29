#Requires -RunAsAdministrator
# Zero-contact acceptance test for a client patched by tef-modder. TEST ONLY - this is not part of the app.
#
# While the game starts, connects to tef-server and logs in, it proves that no DNS lookup of and no connection to
# any original host happens:
#   1. hosts file: the original host names point at a canary address (127.0.0.2) where listeners log every hit
#      (lines tagged "# tef-modder-canary"; the whole hosts file is restored from a copy at the end);
#   2. the Windows DNS-Client operational log records every name the system resolves (its previous on/off state
#      is restored at the end);
#   3. pktmon captures any packet to/from the original servers' IP addresses (incl. the DirectPlay IP literals)
#      and the canary address.
# Prerequisites: tef-server running; tef-emulator's own hosts entries off (tools\hosts.ps1 off), otherwise they
# would shadow the canary.
#
# Usage (admin PowerShell):  powershell -ExecutionPolicy Bypass -File tools\zero-contact-test.ps1 [-Seconds 120]
param(
    [string]$Game = 'C:\Program Files (x86)\Tale of Tales\The Endless Forest 3',
    [int]$Seconds = 120,
    [string]$Out = (Join-Path (Split-Path $PSScriptRoot -Parent) 'zero-contact')
)
$ErrorActionPreference = 'Stop'
$tag = '# tef-modder-canary'
$canary = '127.0.0.2'
$names = @('tale-of-tales.com', 'www.tale-of-tales.com', 'users.telenet.be', 'thalia.ion.lu', 'tales2.demo.ibbt.be')
# Original servers: tale-of-tales.com (85.93.212.50 in tef-emulator's capture), the DirectPlay host in the original
# server_ip.txt, and the two IP literals found in WebBasedObjects3.4.cgr.
$ips = @('85.93.212.50', '88.214.57.136', '80.90.47.170', '193.191.148.78')
$hostsPath = "$env:SystemRoot\System32\drivers\etc\hosts"
$dnsLog = 'Microsoft-Windows-DNS-Client/Operational'

if (Select-String -Path $hostsPath -Pattern '# tef-emulator' -Quiet) {
    throw 'tef-emulator hosts entries are active and would shadow the canary. Run: tef-emulator\tools\hosts.ps1 off'
}
if (Get-Process ForestViewer -ErrorAction SilentlyContinue) { throw 'Close the game first.' }

New-Item -ItemType Directory -Force $Out | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$canaryLog = Join-Path $Out "canary-$stamp.log"
$etl = Join-Path $Out "capture-$stamp.etl"
$hostsCopy = Join-Path $Out "hosts-backup-$stamp"
Copy-Item $hostsPath $hostsCopy
$dnsWasEnabled = (Get-WinEvent -ListLog $dnsLog).IsEnabled
New-Item -ItemType File -Force $canaryLog | Out-Null
$jobs = @()
$t0 = Get-Date
try {
    Add-Content -Path $hostsPath -Encoding ASCII -Value ("`r`n" + (($names | ForEach-Object { "$canary $_ $tag" }) -join "`r`n"))
    ipconfig /flushdns | Out-Null

    foreach ($port in 80, 443) {
        $jobs += Start-Job -ArgumentList $canary, $port, $canaryLog -ScriptBlock {
            param($ip, $port, $log)
            $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Parse($ip)), $port
            $l.Start()
            while ($true) { $c = $l.AcceptTcpClient(); Add-Content $log "$(Get-Date -Format o) TCP $port connection from $($c.Client.RemoteEndPoint)"; $c.Close() }
        }
    }
    $jobs += Start-Job -ArgumentList $canary, $canaryLog -ScriptBlock {
        param($ip, $log)
        try { $u = New-Object Net.Sockets.UdpClient (New-Object Net.IPEndPoint ([Net.IPAddress]::Parse($ip)), 25857) }
        catch { Add-Content $log "note: UDP canary not started ($($_.Exception.Message)); DNS log and pktmon still cover it"; return }
        $ep = New-Object Net.IPEndPoint ([Net.IPAddress]::Any), 0
        while ($true) { $null = $u.Receive([ref]$ep); Add-Content $log "$(Get-Date -Format o) UDP 25857 datagram from $ep" }
    }

    wevtutil sl $dnsLog /e:true
    wevtutil cl $dnsLog

    pktmon stop 2>$null | Out-Null
    pktmon filter remove | Out-Null
    $i = 0
    foreach ($ip in $ips + $canary) { $i++; pktmon filter add "TEFZC$i" -i $ip | Out-Null }
    pktmon start --capture --pkt-size 0 --file-size 64 --file-name $etl | Out-Null

    Write-Host "Starting the game for $Seconds s. Connect and log in now (tef-server must be running)." -ForegroundColor Cyan
    Start-Process "$Game\ForestViewer.exe" -ArgumentList 'Q3DStart.q3d' -WorkingDirectory $Game | Out-Null
    Start-Sleep -Seconds $Seconds
}
finally {
    Get-Process ForestViewer -ErrorAction SilentlyContinue | Stop-Process -Force
    pktmon stop 2>$null | Out-Null
    pktmon filter remove 2>$null | Out-Null
    Copy-Item $hostsCopy $hostsPath -Force
    ipconfig /flushdns | Out-Null
    $jobs | Stop-Job -PassThru | Remove-Job -Force
    Write-Host 'Undone: hosts file restored, DNS cache flushed, pktmon filters removed, canary stopped.'
}

# ---- evaluate ----
$fail = 0
$dnsHits = @(Get-WinEvent -FilterHashtable @{ LogName = $dnsLog; StartTime = $t0 } -ErrorAction SilentlyContinue |
    Where-Object { $m = $_.Message; $names | Where-Object { $m -match [regex]::Escape($_) } })
if (-not $dnsWasEnabled) { wevtutil sl $dnsLog /e:false }
Write-Host "DNS lookups of original hosts: $($dnsHits.Count)"
$dnsHits | Select-Object -First 20 | ForEach-Object { Write-Host "  $($_.TimeCreated) $($_.Message.Split("`n")[0])" }
if ($dnsHits.Count) { $fail++ }

$canaryHits = @(Get-Content $canaryLog | Where-Object { $_ -notmatch '^note:' })
Write-Host "Canary hits: $($canaryHits.Count)"
$canaryHits | ForEach-Object { Write-Host "  $_" }
Get-Content $canaryLog | Where-Object { $_ -match '^note:' } | ForEach-Object { Write-Host "  $_" }
if ($canaryHits.Count) { $fail++ }

$txt = Join-Path $Out "capture-$stamp.txt"
pktmon etl2txt $etl --out $txt | Out-Null
$ipPattern = (($ips + $canary) | ForEach-Object { [regex]::Escape($_) }) -join '|'
# Packet lines look like "... IP: a.b.c.d.port > e.f.g.h.port: UDP ..."; header lines (filters) have no '>'.
$pkts = @(Get-Content $txt -ErrorAction SilentlyContinue | Where-Object { $_ -match '>' -and $_ -match $ipPattern })
Write-Host "Packets to/from original server IPs or the canary: $($pkts.Count)  (capture: $etl)"
$pkts | Select-Object -First 10 | ForEach-Object { Write-Host "  $_" }
if ($pkts.Count) { $fail++ }

if ($fail -eq 0) { Write-Host 'PASS: no lookup of and no contact with any original host.' -ForegroundColor Green }
else { Write-Host 'FAIL: see above.' -ForegroundColor Red; exit 1 }

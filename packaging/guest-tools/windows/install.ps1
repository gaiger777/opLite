# Orbivisor 게스트 도구 설치 — Windows(계획 96 설계 §4.6). cloudbase-init 첫 부팅 스크립트나 사람이 돈다.
#   powershell -ExecutionPolicy Bypass -File D:\windows\install.ps1 [-Kind auto|qemu_ga|orbivisor]
# vioserial 드라이버(VirtIO Serial)가 있어야 어떤 에이전트도 포트를 연다: 없으면 virtio-win CD가 붙어 있을 때 거기서 깐다.
# auto·qemu_ga: virtio-win CD의 qemu-ga MSI, auto는 그것이 없으면 이 CD의 Orbivisor 에이전트 MSI.
param([ValidateSet('auto', 'qemu_ga', 'orbivisor')][string]$Kind = 'auto')
$ErrorActionPreference = 'Stop'
$log = Join-Path $env:ProgramData 'Orbivisor\tools.log'
New-Item -ItemType Directory -Force -Path (Split-Path $log) | Out-Null
function Log($m) { $line = "$(Get-Date -Format o) $m"; Write-Output "orbivisor-tools: $m"; Add-Content -Path $log -Value $line }

$tools = (Get-Volume | Where-Object FileSystemLabel -eq 'OBVTOOLS' | Select-Object -First 1).DriveLetter
if (-not $tools) { Log 'no OBVTOOLS CD'; exit 1 }
$tools = "${tools}:"
$virtio = Get-Volume | Where-Object { $_.DriveLetter -and (Test-Path "$($_.DriveLetter):\guest-agent") } | Select-Object -First 1
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
Log "start: kind=$Kind arch=$arch tools=$tools virtio=$($virtio.DriveLetter)"

if ($Kind -ne 'orbivisor' -and (Get-Service QEMU-GA -ErrorAction SilentlyContinue).Status -eq 'Running') { Log 'qemu-ga is already running'; exit 0 }
if ($Kind -ne 'qemu_ga' -and (Get-Service OrbivisorAgent -ErrorAction SilentlyContinue)) { Log 'orbivisor-agent is already installed'; exit 0 }

# VirtIO Serial 드라이버
if (-not (Get-PnpDevice -FriendlyName '*VirtIO Serial*' -Status OK -ErrorAction SilentlyContinue)) {
    if (-not $virtio) { Log 'the VirtIO Serial driver is missing; attach the virtio-win ISO and run this again'; exit 1 }
    $inf = Get-ChildItem -Recurse "$($virtio.DriveLetter):\vioserial" -Filter vioser.inf | Where-Object FullName -match "\\$arch\\" | Select-Object -First 1
    pnputil /add-driver $inf.FullName /install | Out-Null
    Log 'installed the VirtIO Serial driver'
}

function Install-Msi($path) {
    $p = Start-Process msiexec.exe -ArgumentList "/i `"$path`" /qn /norestart" -Wait -PassThru
    return $p.ExitCode -eq 0
}

if ($Kind -ne 'orbivisor') {
    $msi = if ($virtio) { Get-ChildItem "$($virtio.DriveLetter):\guest-agent" -Filter "qemu-ga-*$($arch -replace 'x64','x86_64')*.msi" -ErrorAction SilentlyContinue | Select-Object -First 1 }
    if ($msi -and (Install-Msi $msi.FullName)) { Log 'installed qemu-ga'; exit 0 }
    Log 'qemu-ga MSI not available'
    if ($Kind -eq 'qemu_ga') { exit 1 }
}
$own = Join-Path $tools "windows\orbivisor-agent-$arch.msi"
$want = (Select-String -Path (Join-Path $tools 'SHA256SUMS') -Pattern " windows/orbivisor-agent-$arch.msi$").Line -split ' ' | Select-Object -First 1
if ((Get-FileHash $own -Algorithm SHA256).Hash.ToLower() -ne $want) { Log "checksum mismatch for $own"; exit 1 }
if (Install-Msi $own) { Log 'installed orbivisor-agent'; exit 0 }
Log 'failed'
exit 1

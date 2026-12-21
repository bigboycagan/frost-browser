# Frost Browser - Authenticode imzalama
# Kullanim (Windows, Windows SDK yuklu):
#   $env:FROST_CERT_PATH = "C:\sertifika\frost.pfx"
#   $env:FROST_CERT_PASSWORD = "..."
#   .\scripts\sign-windows.ps1 "src-tauri\target\release\FrostBrowser.exe" "src-tauri\target\release\bundle\nsis\Frost Browser_0.2.0_x64-setup.exe"
# Sertifika yoksa bu adimi atla: imzasiz surum calisir ama Windows SmartScreen uyarisi gosterir.
param([Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)][string[]]$Files)
$ErrorActionPreference = "Stop"
if (-not $env:FROST_CERT_PATH) { throw "FROST_CERT_PATH tanimli degil. Gecerli bir kod imzalama sertifikasi (.pfx) gerekir." }
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter signtool.exe |
  Where-Object { $_.FullName -match "x64" } | Sort-Object FullName -Descending | Select-Object -First 1
if (-not $signtool) { throw "signtool.exe bulunamadi. Windows SDK'yi kur." }
foreach ($f in $Files) {
  & $signtool.FullName sign /f $env:FROST_CERT_PATH /p $env:FROST_CERT_PASSWORD /fd sha256 /tr http://timestamp.digicert.com /td sha256 /d "Frost Browser" $f
  if ($LASTEXITCODE -ne 0) { throw "Imzalama basarisiz: $f" }
  & $signtool.FullName verify /pa /v $f
  if ($LASTEXITCODE -ne 0) { throw "Imza dogrulanamadi: $f" }
  Write-Host "Imzalandi ve dogrulandi: $f"
}

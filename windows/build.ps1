param([Parameter(Mandatory)][string]$PublicKey,
      [Parameter(Mandatory)][guid]$UpgradeCode,
      [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$key = [Convert]::FromBase64String((Get-Content -Raw -LiteralPath $PublicKey).Trim())
if ($key.Length -ne 32) { throw 'Expected a 32-byte public key' }
$vendor = Join-Path $PSScriptRoot '../c/vendor/monocypher'
$tmp = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
try {
    @"
static const uint8_t public_key[32] = { $($key -join ',') };
static const wchar_t upgrade_code[] = L"$($UpgradeCode.ToString('B'))";
"@ | Set-Content -Encoding ascii "$tmp/identity.h"
    clang -O2 -I "$tmp" -I "$vendor" "$PSScriptRoot/verify.c" "$vendor/monocypher.c" "$vendor/monocypher-ed25519.c" -lmsi -o "$Destination"
    if ($LASTEXITCODE) { throw 'Could not build MSI verifier' }
} finally { Remove-Item -Recurse -Force -LiteralPath $tmp.FullName }

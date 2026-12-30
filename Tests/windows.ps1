# Disposable hosted Windows runner only. Install a real per-machine fixture and
# exercise the production verifier, GUI waiter, msiexec and user-session relaunch.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Requires a disposable CI runner' }
$root = Resolve-Path "$PSScriptRoot/.."
$dir = Join-Path $env:ProgramFiles 'Updater fixture'
$code = '226c4727-1e07-4bb3-9c90-5535b8b0628a'
New-Item -ItemType Directory -Path $dir | Out-Null
Set-Location $env:RUNNER_TEMP
openssl genpkey -algorithm Ed25519 -out key.pem
openssl pkey -in key.pem -pubout -outform DER -out key.der
$key = [IO.File]::ReadAllBytes("$PWD/key.der")
[Convert]::ToBase64String($key[-32..-1]) | Set-Content -Encoding ascii public.key
$verifier = "$dir/app-update-verify.exe"
& "$root/windows/build.ps1" public.key $code $verifier
@'
#include <windows.h>
#include <stdio.h>
int main(int argc, char **argv) {
    if (argc > 1) { Sleep(60000); return 0; }
    FILE *f = fopen("reopened.txt", "w");
    if (!f) return 1;
    fclose(f);
    return 0;
}
'@ | Set-Content -Encoding ascii probe.c
clang probe.c -o "$dir/probe.exe"
@"
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Package Name="Updater test" Manufacturer="Test" Version="2.0.0" UpgradeCode="$code" Scope="perMachine">
    <MediaTemplate EmbedCab="yes"/>
    <StandardDirectory Id="ProgramFiles64Folder"><Directory Id="INSTALLFOLDER" Name="Updater fixture">
      <Component Id="Payload"><File Source="installed.txt"/></Component>
    </Directory></StandardDirectory>
    <Feature Id="Main"><ComponentRef Id="Payload"/></Feature>
  </Package>
</Wix>
"@ | Set-Content fixture.wxs
'payload' | Set-Content installed.txt
wix build fixture.wxs -arch x64 -o fixture.msi
if ($LASTEXITCODE) { throw 'MSI build failed' }
openssl pkeyutl -sign -inkey key.pem -rawin -in fixture.msi -out fixture.msi.sig
$version = '2.0.0'
$url = "$PWD\fixture.msi"
$digest = (Get-FileHash $url).Hash
& $verifier $url "$url.sig" '1.0.0'
if (!$LASTEXITCODE) { throw 'Wrong version accepted' }
$bad = [IO.File]::ReadAllBytes("$url.sig")
$bad[0] = $bad[0] -bxor 1
[IO.File]::WriteAllBytes("$PWD/bad.sig", $bad)
& $verifier $url "$PWD/bad.sig" $version
if (!$LASTEXITCODE) { throw 'Invalid signature accepted' }
& $verifier $url "$url.sig" $version
if ($LASTEXITCODE) { throw "Verification failed: $LASTEXITCODE" }
$probe = Start-Process "$dir/probe.exe" -ArgumentList wait -PassThru
$guiPid = $probe.Id
$script = (Get-Content -Raw "$root/app_updater/windows.blood").Split([string[]]@('r#"'),'None')[1].Split([string[]]@('"#'),'None')[0]
# Replace only the network source and installer UI for the hosted runner.
$script = $script -replace '(?m)^    & \$curl .* -o ("?\$file(?:\.sig)?"?) ("?\$url(?:\.sig)?"?)\r?$', '    Copy-Item $2 -Destination $1'
$script = $script.Replace("'/qb'", "'/qn'")
$session = New-Item -ItemType Directory -Path "$PWD/session"
New-Item -ItemType File -Path "$session/cancel" | Out-Null
try {
    & ([scriptblock]::Create($script))
    throw 'Cancellation ignored'
} catch { if ($_.Exception.Message -ne 'Update cancelled') { throw } }
Remove-Item "$session/cancel"
$partial = $script.Replace('Copy-Item $url -Destination $file', 'Set-Content -Path $file -Value partial; throw "Interrupted download"')
if ($partial -eq $script) { throw 'Download fixture did not match' }
try {
    & ([scriptblock]::Create($partial))
    throw 'Interrupted download accepted'
} catch { if ($_.Exception.Message -ne 'Interrupted download') { throw } }
if ($probe.HasExited -or (Test-Path "$dir/installed.txt")) { throw 'Failed update disturbed installation' }
& ([scriptblock]::Create($script))
if ((Get-Content "$session/phase") -ne 'installing') { throw 'Missing phase' }
if (Test-Path "$dir/installed.txt") { throw 'Installed before process exit' }
$probe.Kill()
for ($i=0; $i -lt 90; $i++) {
    if ((Test-Path "$dir/reopened.txt") -and (Test-Path "$dir/installed.txt")) { exit 0 }
    Start-Sleep 1
}
throw 'MSI installation or relaunch failed'

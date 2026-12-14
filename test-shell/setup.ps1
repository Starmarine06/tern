#Requires -RunAsAdministrator
# Creates a throwaway standard account for the shell test. Does not touch your own account.
$ErrorActionPreference = 'Stop'
$user = 'terntest'
$exe = Join-Path $PSScriptRoot '..\target\release\tern-probe.exe'
if (-not (Test-Path $exe)) { throw "Build first: cargo build --release" }

if (Get-LocalUser -Name $user -ErrorAction SilentlyContinue) {
    Write-Host "Account $user already exists."
} else {
    do { $password = Read-Host "Choose a password for the new $user account" -AsSecureString }
    while ($password.Length -eq 0)
    New-LocalUser -Name $user -Password $password -PasswordNeverExpires -Description 'Tern shell test, safe to delete' | Out-Null
    # S-1-5-32-545 is the standard Users group, so this is not an administrator.
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user
}

New-Item -ItemType Directory -Force C:\TernTest, C:\Users\Public\TernTest | Out-Null
Copy-Item $exe C:\TernTest\tern-probe.exe -Force
# Only admins may replace the program; the test account may run it.
icacls C:\TernTest /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
icacls C:\Users\Public\TernTest /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null

$link = (New-Object -ComObject WScript.Shell).CreateShortcut('C:\Users\Public\Desktop\Start Tern shell test.lnk')
$link.TargetPath = 'C:\TernTest\tern-probe.exe'
$link.Save()

Write-Host ''
Write-Host 'Ready. Press Win+L, choose terntest, sign in, and double-click "Start Tern shell test".'

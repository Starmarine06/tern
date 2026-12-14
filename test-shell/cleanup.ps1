#Requires -RunAsAdministrator
# Removes the test account and everything setup.ps1 made. Reports are copied here first.
$ErrorActionPreference = 'Stop'
$user = 'terntest'
if (Test-Path C:\Users\Public\TernTest\*.txt) { Copy-Item C:\Users\Public\TernTest\*.txt $PSScriptRoot -Force }

$account = Get-LocalUser -Name $user -ErrorAction SilentlyContinue
if ($account) {
    $sid = $account.SID.Value
    $userProfile = Get-CimInstance Win32_UserProfile -Filter "SID='$sid'"
    if ($userProfile -and $userProfile.Loaded) { throw "$user is still signed in. Sign it out (or restart) and run this again." }
    if ($userProfile) { $userProfile | Remove-CimInstance }
    Remove-LocalUser -Name $user
}
Remove-Item C:\TernTest, C:\Users\Public\TernTest -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item 'C:\Users\Public\Desktop\Start Tern shell test.lnk' -Force -ErrorAction SilentlyContinue
Write-Host 'Test account and files removed.'

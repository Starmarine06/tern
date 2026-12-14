# Stands in for a browser's "Show in folder", for the test in reveal.rs.
$ErrorActionPreference = 'Stop'
Add-Type -Name Shell -Namespace Test -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)]
public static extern int SHParseDisplayName(string name, IntPtr bind, out IntPtr id, uint attributes, out uint found);
[DllImport("shell32.dll")]
public static extern int SHOpenFolderAndSelectItems(IntPtr folder, uint count, IntPtr[] items, uint flags);
'@
function Get-Id($path) {
    $id = [IntPtr]::Zero
    $found = [uint32]0
    $code = [Test.Shell]::SHParseDisplayName($path, [IntPtr]::Zero, [ref]$id, 0, [ref]$found)
    if ($code -ne 0) { throw "could not parse $path : $code" }
    $id
}
$folder = Get-Id $env:TERN_FOLDER
$items = [IntPtr[]]@($env:TERN_FILES -split '\|' | ForEach-Object { Get-Id $_ })
$code = [Test.Shell]::SHOpenFolderAndSelectItems($folder, $items.Length, $items, 0)
"result 0x{0:X8}" -f $code

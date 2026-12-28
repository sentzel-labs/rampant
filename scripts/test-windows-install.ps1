# Run in a fresh PowerShell process. Use a disposable tree and restore the user PATH.
$ErrorActionPreference = 'Stop'
$env:RAMPANT_VERSION = $env:RAMPANT_BUILD_ID
$env:RAMPANT_INSTALL_FROM = (Resolve-Path 'target\windows-release').Path
# TEMP may use a short user name while the shortcut and PATH use its long form.
$dir = Join-Path ([IO.Path]::GetFullPath($env:TEMP)) "Rampant test $([guid]::NewGuid())"
$env:RAMPANT_INSTALL_DIR = $dir
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rampant.lnk'
if (Test-Path -LiteralPath $shortcut) { throw 'Refusing to touch an existing Rampant shortcut.' }
$key = Get-Item 'HKCU:\Environment'
$old = $key.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
if ($null -ne $old) { $kind = $key.GetValueKind('Path') }
try {
    $script = Get-Content -Raw -LiteralPath '.\install.ps1'
    Invoke-Expression $script
    $retired = Join-Path $dir '.rampant-stage-test'
    [void][IO.Directory]::CreateDirectory($retired)
    Set-Content -LiteralPath (Join-Path $retired '.rampant-update-owner') -Value "made by rampant's updater; safe to delete"
    Set-Content -LiteralPath (Join-Path $retired 'rampant.exe') -Value 'old'
    & .\install.ps1
    if (Test-Path -LiteralPath $retired) { throw 'Stale update backup.' }
    $corrupt = Join-Path $env:TEMP "Rampant invalid $([guid]::NewGuid())"
    [void][IO.Directory]::CreateDirectory($corrupt)
    try {
        $name = "rampant-$env:RAMPANT_VERSION-windows-x86_64.tar.gz"
        Copy-Item -LiteralPath (Join-Path $env:RAMPANT_INSTALL_FROM "$name.sha256") -Destination $corrupt
        Set-Content -LiteralPath (Join-Path $corrupt $name) -Value 'damaged'
        $env:RAMPANT_INSTALL_FROM = $corrupt
        try {
            & .\install.ps1
            throw 'Accepted a corrupt archive.'
        } catch {
            if ($_.Exception.Message -notlike 'Checksum mismatch*') { throw }
        }
    } finally {
        Remove-Item -LiteralPath $corrupt -Recurse -Force
    }
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    if ($target -ne (Join-Path $dir 'rampant-app.exe')) { throw 'Wrong shortcut target.' }
    $path = (Get-Item 'HKCU:\Environment').GetValue('Path')
    if (@($path -split ';' | Where-Object { $_ -eq $dir }).Count -ne 1) { throw 'Expected one PATH entry.' }
    $version = & (Join-Path $dir 'rampant.exe') --version
    if ($version -ne "rampant $env:RAMPANT_VERSION") { throw "Wrong version: $version" }
    & .\install.ps1 -Uninstall
    if ((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath $shortcut)) { throw 'Incomplete uninstall.' }
    if (((Get-Item 'HKCU:\Environment').GetValue('Path') -split ';') -contains $dir) { throw 'Stale PATH entry.' }
} finally {
    if ($null -eq $old) { Remove-ItemProperty 'HKCU:\Environment' -Name Path -ErrorAction SilentlyContinue }
    else { Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $old -Type $kind }
    if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut }
    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
}

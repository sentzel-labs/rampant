# irm https://raw.githubusercontent.com/sentzel-labs/rampant/main/install.ps1 | iex
# With a local copy, use .\install.ps1 -Uninstall to remove the programs.
param([switch]$Uninstall)

function Install-Rampant {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or [Environment]::OSVersion.Version.Build -lt 17763) {
        throw 'Rampant requires x64 Windows 10 1809 or later.'
    }
    $dir = if ($env:RAMPANT_INSTALL_DIR) { [IO.Path]::GetFullPath($env:RAMPANT_INSTALL_DIR) } else {
        Join-Path $env:LOCALAPPDATA 'Programs\Rampant'
    }
    $dir = $dir.TrimEnd('\')
    if ($dir.Contains(';')) { throw 'The installation path cannot contain a semicolon.' }
    # The Start menu shortcut opens the terminal UI in a console window.
    $exe = Join-Path $dir 'rampant.exe'
    # What the shortcut of an installation with the desktop app opened.
    $appExe = Join-Path $dir 'rampant-app.exe'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rampant.lnk'
    $shell = New-Object -ComObject WScript.Shell
    if ((Test-Path -LiteralPath $shortcut) -and $shell.CreateShortcut($shortcut).TargetPath -notin @($exe, $appExe)) {
        throw "The shortcut $shortcut belongs to a different installation."
    }
    $marker = Join-Path $dir '.rampant-windows'
    $installed = Test-Path -LiteralPath $dir
    if ($installed) {
        $item = Get-Item -LiteralPath $dir -Force
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            !(Test-Path -LiteralPath $marker -PathType Leaf) -or
            (Get-Content -Raw -LiteralPath $marker).Trim() -notmatch '^rampant-windows \d+\.\d+\.\d+$') {
            throw "Refusing to replace $dir, which isn't a Rampant installation."
        }
    }
    $files = @('rampant.exe','rampantd.exe','rampant-shim.exe','rampant-tui.exe','LICENSE','THIRD_PARTY_LICENSES','.rampant-windows')
    # Files of an installation with the desktop app, which an upgrade replaces.
    $legacy = @('rampant-app.exe')
    if ($installed) {
        # A previous update may have left mapped binaries until their processes exited.
        foreach ($stage in (Get-ChildItem -LiteralPath $dir -Directory -Force -Filter '.rampant-stage-*')) {
            if ($stage.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
            $owner = Join-Path $stage.FullName '.rampant-update-owner'
            if (!(Test-Path -LiteralPath $owner -PathType Leaf) -or
                (Get-Content -Raw -LiteralPath $owner).Trim() -ne "made by rampant's updater; safe to delete") { continue }
            foreach ($name in $files + $legacy) {
                $oldFile = Join-Path $stage.FullName $name
                if (Test-Path -LiteralPath $oldFile -PathType Leaf) { Remove-Item -LiteralPath $oldFile -Force }
            }
            Remove-Item -LiteralPath $owner -Force
            if (!(Get-ChildItem -LiteralPath $stage.FullName -Force)) { [IO.Directory]::Delete($stage.FullName) }
        }
        $extra = Get-ChildItem -LiteralPath $dir -Force | Where-Object { $_.Name -notin ($files + $legacy + '.rampant-install.lock') }
        if ($extra -and !$Uninstall) { throw "Unexpected files in $dir. Use rampant update instead." }
        foreach ($name in $files + $legacy) {
            $path = Join-Path $dir $name
            if (Test-Path -LiteralPath $path -PathType Leaf) {
                try { [IO.File]::Open($path, 'Open', 'ReadWrite', 'None').Dispose() }
                catch { throw "Cannot replace $path. Quit Rampant and stop its sessions first." }
            }
        }
    }
    if ($Uninstall) {
        if (!$installed) { throw "No Rampant installation in $dir." }
        foreach ($name in $files + $legacy + '.rampant-install.lock') {
            $file = Join-Path $dir $name
            if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file -Force }
        }
        if (!(Get-ChildItem -LiteralPath $dir -Force)) { [IO.Directory]::Delete($dir) }
        if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut }
    } else {
        $releases = 'https://github.com/sentzel-labs/rampant/releases'
        $version = $env:RAMPANT_VERSION
        if (!$version) {
            $response = [Net.WebRequest]::Create("$releases/latest").GetResponse()
            try { $version = $response.ResponseUri.Segments[-1] -replace '^v','' }
            finally { $response.Close() }
        }
        if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid release version $version" }
        $parent = Split-Path -Parent $dir
        [void][IO.Directory]::CreateDirectory($parent)
        $work = Join-Path $parent ".rampant-install-$([guid]::NewGuid())"
        [void][IO.Directory]::CreateDirectory($work)
        $previous = Join-Path $work 'previous'
        $published = $false
        try {
            $archive = "rampant-$version-windows-x86_64.tar.gz"
            foreach ($name in @($archive, "$archive.sha256")) {
                $out = Join-Path $work $name
                if ($env:RAMPANT_INSTALL_FROM) {
                    Copy-Item -LiteralPath (Join-Path $env:RAMPANT_INSTALL_FROM $name) -Destination $out
                } else {
                    Invoke-WebRequest -UseBasicParsing -Uri "$releases/download/v$version/$name" -OutFile $out
                }
            }
            $path = Join-Path $work $archive
            $expected = ((Get-Content -Raw -LiteralPath "$path.sha256") -split '\s+')[0]
            if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $expected) {
                throw "Checksum mismatch for $archive."
            }
            & "$env:SystemRoot\System32\tar.exe" -xzf $path -C $work
            if ($LASTEXITCODE) { throw "Failed to extract $archive." }
            $tree = Join-Path $work 'rampant-windows'
            foreach ($name in $files) {
                if (!(Test-Path -LiteralPath (Join-Path $tree $name) -PathType Leaf)) { throw "Missing $name." }
            }
            if ((Get-Content -Raw -LiteralPath (Join-Path $tree '.rampant-windows')).Trim() -ne "rampant-windows $version") {
                throw "Unexpected version in $archive."
            }
            if ($installed) { [IO.Directory]::Move($dir, $previous) }
            try {
                [IO.Directory]::Move($tree, $dir)
                $published = $true
            }
            catch {
                if ($installed) { [IO.Directory]::Move($previous, $dir) }
                throw
            }
        } finally {
            if (!(Test-Path -LiteralPath $previous) -or $published) {
                Remove-Item -LiteralPath $work -Recurse -Force
            }
        }
        $link = $shell.CreateShortcut($shortcut)
        $link.TargetPath = $exe
        $link.WorkingDirectory = $env:USERPROFILE
        $link.Save()
    }

    $key = Get-Item 'HKCU:\Environment'
    $old = $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    function Edit-Path([string]$value) {
        $entries = @($value -split ';' | Where-Object { $_.TrimEnd('\') -ne $dir })
        if ($Uninstall) { return $entries -join ';' }
        if ($entries.Count -ne ($value -split ';').Count) { return $value }
        if (!$value) { return $dir }
        return "$value;$dir"
    }
    $updated = Edit-Path $old
    if ($updated -cne $old) {
        Set-ItemProperty -LiteralPath 'HKCU:\Environment' -Name Path -Value $updated -Type ExpandString
        if (!('Rampant.Env' -as [type])) {
            Add-Type -Namespace Rampant -Name Env -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam,
    string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
'@
        }
        $result = [UIntPtr]::Zero
        [void][Rampant.Env]::SendMessageTimeout([IntPtr]0xffff, 0x1a, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$result)
    }
    $env:Path = Edit-Path $env:Path
    if ($Uninstall) { Write-Host "Removed Rampant from $dir. Your data is unchanged." }
    else { Write-Host "Installed Rampant $version in $dir. Run rampant in a new terminal, or open Rampant from Start." }
}

Install-Rampant

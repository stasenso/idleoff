[CmdletBinding()]
param([string]$ReleaseTag)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Find-Tool {
    param([string]$Name, [string]$Fallback)

    $command = Get-Command -Name "$Name.exe" -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($command) {
        return $command.Source
    }
    if ($Fallback -and (Test-Path -LiteralPath $Fallback -PathType Leaf)) {
        return $Fallback
    }
    throw "$Name was not found. See README.md for the build requirements."
}

function Invoke-Tool {
    param([string]$Path, [string[]]$Arguments)

    & $Path @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$(Split-Path -Leaf $Path) failed with exit code $LASTEXITCODE."
    }
}

$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$wixVersion = '4.0.4'
$extensions = @('WixToolset.UI.wixext', 'WixToolset.Util.wixext')
$oldRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $root
try {
    $cargo = Find-Tool cargo
    $rustc = Find-Tool rustc
    $null = Find-Tool dotnet (Join-Path $env:ProgramFiles 'dotnet/dotnet.exe')
    $wix = Find-Tool wix (Join-Path $env:USERPROFILE '.dotnet/tools/wix.exe')
    Invoke-Tool -Path $rustc -Arguments @('--version')

    $actualWixVersion = (Invoke-Tool -Path $wix -Arguments @('--version')) -join ' '
    if (($actualWixVersion -split '\+', 2)[0].Trim() -ne $wixVersion) {
        throw "Expected WiX $wixVersion, found $actualWixVersion."
    }
    $installedExtensions = Invoke-Tool -Path $wix -Arguments @('extension', 'list', '--global')
    foreach ($extension in $extensions) {
        if (-not ($installedExtensions -match "^$([regex]::Escape($extension))\s+$([regex]::Escape($wixVersion))(\s|$)")) {
            throw "Missing $extension $wixVersion. Run wix extension add --global $extension/$wixVersion."
        }
    }

    $metadata = (Invoke-Tool -Path $cargo -Arguments @('metadata', '--format-version', '1', '--no-deps', '--locked')) |
        ConvertFrom-Json
    $binaries = @('idleoff-service', 'idleoff-agent', 'idleoff-tray')
    $packages = @($metadata.packages | Where-Object {
        $_.id -in $metadata.workspace_members -and $_.name -in $binaries
    })
    if ($packages.Count -ne $binaries.Count) {
        throw 'Cargo workspace metadata must contain the service, agent, and tray packages.'
    }
    $versions = @($packages.version | Sort-Object -Unique)
    if ($versions.Count -ne 1 -or $versions[0] -notmatch '^(\d{1,3})\.(\d{1,3})\.(\d{1,5})$' -or
        [int]$Matches[1] -gt 255 -or [int]$Matches[2] -gt 255 -or [int]$Matches[3] -gt 65535) {
        throw 'The packages must share an MSI-compatible X.Y.Z version (maximum 255.255.65535).'
    }
    $version = $versions[0]
    if ($PSBoundParameters.ContainsKey('ReleaseTag') -and $ReleaseTag -cne "v$version") {
        throw "Release tag '$ReleaseTag' does not match Cargo version 'v$version'."
    }

    # Preserve caller flags and place the static CRT setting last for the MSI build.
    $separator = [char]0x1f
    $rustFlags = if ($oldRustFlags) {
        $oldRustFlags
    } elseif ($env:RUSTFLAGS) {
        ($env:RUSTFLAGS.Trim() -split ' +') -join $separator
    }
    $env:CARGO_ENCODED_RUSTFLAGS = (@($rustFlags, '-Ctarget-feature=+crt-static') |
        Where-Object { $_ }) -join $separator
    Invoke-Tool -Path $cargo -Arguments @('build', '--workspace', '--release', '--locked', '--target', $target)

    $binDir = Join-Path $metadata.target_directory "$target/release"
    foreach ($binary in $binaries) {
        if (-not (Test-Path -LiteralPath (Join-Path $binDir "$binary.exe") -PathType Leaf)) {
            throw "Cargo did not produce $binary.exe in $binDir."
        }
    }

    $outputDir = Join-Path $root 'target/installer'
    $intermediate = Join-Path $outputDir 'obj'
    New-Item -Path $intermediate -ItemType Directory -Force | Out-Null
    $msi = Join-Path $outputDir "IdleOff-$version-x64.msi"
    $action = Join-Path $intermediate 'validate-directory.dll'
    $installer = Join-Path $root 'installer'
    Invoke-Tool -Path $rustc -Arguments @(
        '--edition=2021', '--crate-type=cdylib', '--target', $target,
        '-Ctarget-feature=+crt-static', '-Copt-level=s', '-Cpanic=abort', '-Cstrip=symbols',
        '-o', $action, (Join-Path $installer 'validate-directory.rs')
    )

    Push-Location -LiteralPath $installer
    try {
        $wixArguments = @(
            'build', 'Package.wxs', '-arch', 'x64',
            '-d', "ProductVersion=$version", '-d', "BinDir=$binDir",
            '-d', "InstallerAction=$action",
            '-intermediateFolder', $intermediate,
            '-pdb', (Join-Path $intermediate "IdleOff-$version-x64.wixpdb"),
            '-o', $msi
        )
        foreach ($extension in $extensions) {
            $wixArguments += @('-ext', "$extension/$wixVersion")
        }
        Invoke-Tool -Path $wix -Arguments $wixArguments
    } finally {
        Pop-Location
    }
    if (-not (Test-Path -LiteralPath $msi -PathType Leaf)) {
        throw "WiX did not produce $msi."
    }
    Write-Output $msi
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldRustFlags
    Pop-Location
}

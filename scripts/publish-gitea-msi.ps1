#Requires -Version 7.0
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$tag = $env:GITHUB_REF_NAME
if ($tag -cnotmatch '^v\d{1,3}\.\d{1,3}\.\d{1,5}$' -or -not $env:GITEA_TOKEN) {
    throw 'Publishing requires an MSI version tag and GITEA_TOKEN.'
}
$root = Split-Path -Parent $PSScriptRoot
$msi = Get-Item -LiteralPath (Join-Path $root "target/installer/IdleOff-$($tag.Substring(1))-x64.msi")
$releases = "$($env:GITHUB_API_URL.TrimEnd('/'))/repos/$env:GITHUB_REPOSITORY/releases"
$headers = @{ Authorization = "token $env:GITEA_TOKEN" }

$release = Invoke-RestMethod -Uri "$releases/tags/$tag" -Headers $headers `
    -SkipHttpErrorCheck -StatusCodeVariable releaseStatus
if ($releaseStatus -eq 404) {
    $body = @{ tag_name = $tag; name = "IdleOff $tag"; draft = $true }
    $release = Invoke-RestMethod -Method Post -Uri $releases -Headers $headers `
        -ContentType 'application/json' -Body ($body | ConvertTo-Json -Compress)
} elseif ($releaseStatus -ne 200) {
    throw "Gitea release lookup failed with HTTP $releaseStatus."
}

$releaseUrl = "$releases/$($release.id)"
if (-not ($release.assets | Where-Object name -CEQ $msi.Name)) {
    $assetName = [uri]::EscapeDataString($msi.Name)
    $null = Invoke-RestMethod -Method Post -Uri "$releaseUrl/assets?name=$assetName" `
        -Headers $headers -Form @{ attachment = $msi }
}
if ($release.draft) {
    $null = Invoke-RestMethod -Method Patch -Uri $releaseUrl -Headers $headers `
        -ContentType 'application/json' -Body '{"draft":false}'
}
Write-Output "Gitea release $tag includes $($msi.Name)."

param([string]$Archive, [string]$Destination, [int]$ParentId)
$ErrorActionPreference = 'Stop'
$stage = Join-Path $PSScriptRoot 'new'
if ($Archive) {
    $source = Join-Path $PSScriptRoot 'archive'
    Expand-Archive -LiteralPath $Archive -DestinationPath $source
    & (Join-Path $source 'Install MyTube.ps1') -StageDirectory $stage
    if (-not (Test-Path -LiteralPath (Join-Path $stage 'mytube.exe') -PathType Leaf)) {
        throw 'The update did not stage MyTube.'
    }
    return
}

$backup = Join-Path $PSScriptRoot 'previous'
try {
    $parent = Get-Process -Id $ParentId -ErrorAction SilentlyContinue
    if ($parent) { $parent.WaitForExit() }
    [IO.Directory]::Move($Destination, $backup)
    try {
        [IO.Directory]::Move($stage, $Destination)
        Start-Process -FilePath (Join-Path $Destination 'mytube.exe') -WorkingDirectory $Destination
    } catch {
        if (Test-Path -LiteralPath $Destination) { [IO.Directory]::Move($Destination, $stage) }
        [IO.Directory]::Move($backup, $Destination)
        throw
    }
} catch {
    (New-Object -ComObject WScript.Shell).Popup($_.Exception.Message, 0, 'MyTube update', 16) | Out-Null
    if ((Test-Path -LiteralPath $backup) -or -not (Test-Path -LiteralPath $Destination)) { exit 1 }
    Start-Process -FilePath (Join-Path $Destination 'mytube.exe') -WorkingDirectory $Destination
}
Remove-Item -LiteralPath $PSScriptRoot -Recurse -Force

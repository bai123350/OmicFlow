# Package an existing OmicFlow x64 release from a Windows checkout.
[CmdletBinding()]
param([string]$Executable)

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Run this packager on Windows.' }
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$target = Join-Path $repo 'target'
if (-not $Executable) { $Executable = Join-Path $target 'release/kagent-desktop.exe' }
$binary = Get-Item -LiteralPath $Executable
$config = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'tauri.conf.json') -Encoding UTF8 -Raw | ConvertFrom-Json
$version = $config.version
if ($binary.Name -ne 'kagent-desktop.exe' -or $binary.Directory.Name -ne 'release' -or
    $binary.VersionInfo.ProductName -ne 'OmicFlow' -or $binary.VersionInfo.ProductVersion -ne $version) {
    throw "Expected a release/kagent-desktop.exe for OmicFlow $version."
}

# Validate the input's PE machine type regardless of the shell's architecture.
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($binary.FullName))
try {
    if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Not a Windows executable.' }
    $reader.BaseStream.Position = 0x3c
    $reader.BaseStream.Position = $reader.ReadInt32()
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'Expected an x64 Windows executable.'
    }
} finally { $reader.Dispose() }

$files = [ordered]@{
    'OmicFlow.exe' = $binary.FullName
    'WINDOWS.md' = Join-Path $PSScriptRoot 'WINDOWS.md'
    'NOTEBOOK.md' = Join-Path $PSScriptRoot 'NOTEBOOK.md'
    'PDF.md' = Join-Path $PSScriptRoot 'PDF.md'
    'HANDOFF.md' = Join-Path $PSScriptRoot 'HANDOFF.md'
    'licenses/pdfjs/LICENSE' = Join-Path $PSScriptRoot 'ui/vendor/pdfjs/LICENSE'
    'licenses/pdfjs/README.md' = Join-Path $PSScriptRoot 'ui/vendor/pdfjs/README.md'
    'architecture/agent/preregistration.md' = Join-Path $repo 'architecture/agent/preregistration.md'
    'architecture/agent/subscriptions.md' = Join-Path $repo 'architecture/agent/subscriptions.md'
    'architecture/agent/study-workflow.md' = Join-Path $repo 'architecture/agent/study-workflow.md'
    'apps/desktop/src/agent/experiments/quality/cases.json' = Join-Path $PSScriptRoot 'src/agent/experiments/quality/cases.json'
    'extensions/.mcp.json' = Join-Path $repo '.mcp.json'
}
foreach ($guide in 'branches','tree','methods','panel','graph','quality','graph-questions','screening-priority','workflow-skill','zotero','search-checklist',
    'sample-overlap','input-check','project-regression','experiment-diff','passages','workflow-history','skill-comparison',
    'research-review','paired','split-audit','score-events','workflow-recovery','model-budget','literature-cooldown',
    'report-groups','matrix-conversion','manuscript-locations','impact','notebook-replay','independent-screening',
    'multiplicity','holdout-material','session-fork','research-evidence','facet-coverage','source-preflight',
    'claim-atoms','facet-dispatch') {
    $files["architecture/agent/$guide.md"] = Join-Path $repo "architecture/agent/$guide.md"
}
foreach ($skill in Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'skills') -Directory | Sort-Object Name) {
    $files["extensions/.agents/skills/$($skill.Name)/SKILL.md"] = Join-Path $skill.FullName 'SKILL.md'
}
foreach ($scriptName in 'kagent_tmux.py','kagent_follow.py','kagent_metrics.py','kagent_pairing.py','kagent_terminal.py','kagent_experiment.py','kagent_environment.py','kagent_comparison.py','kagent_packages.py') {
    $files["remote/$scriptName"] = Join-Path $repo "remote/$scriptName"
}
foreach ($sample in 'station.py','observations.csv') {
    $files["examples/station-trend/$sample"] = Join-Path $repo "examples/station-trend/$sample"
}
foreach ($sample in 'orders.csv','totals.py','totals.R') {
    $files["examples/order-totals/$sample"] = Join-Path $repo "examples/order-totals/$sample"
}
foreach ($sample in 'compare.py','matrix.csv','samples.csv') {
    $files["examples/group-comparison/$sample"] = Join-Path $repo "examples/group-comparison/$sample"
}
[IO.Directory]::CreateDirectory($target) | Out-Null
$destination = Join-Path $target "OmicFlow-$version-windows-x64.zip"
$tempFile = Join-Path $target ("OmicFlow-" + [guid]::NewGuid().ToString('N') + '.part')
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
try {
    $zip = [IO.Compression.ZipFile]::Open($tempFile, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in $files.GetEnumerator()) {
            $entry = $zip.CreateEntry($file.Key, [IO.Compression.CompressionLevel]::Optimal)
            $entry.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            $source = [IO.File]::OpenRead($file.Value)
            try {
                $output = $entry.Open()
                try { $source.CopyTo($output) } finally { $output.Dispose() }
            } finally { $source.Dispose() }
        }
    } finally { $zip.Dispose() }
    if ([IO.File]::Exists($destination)) {
        [IO.File]::Replace($tempFile, $destination, [System.Management.Automation.Language.NullString]::Value)
    } else {
        [IO.File]::Move($tempFile, $destination)
    }
} finally {
    if ([IO.File]::Exists($tempFile)) { [IO.File]::Delete($tempFile) }
}
Get-FileHash -LiteralPath $destination -Algorithm SHA256

param(
    [string]$RepoRoot = "",
    [string]$FidelityReportJson = "",
    [string]$CorpusSummaryJson = "",
    [string]$OutJson = ""
)

$ErrorActionPreference = "Stop"

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
}
if (-not $FidelityReportJson) {
    $FidelityReportJson = Join-Path $RepoRoot "target\fidelity-report-core\report.json"
}
if (-not $CorpusSummaryJson) {
    $CorpusSummaryJson = Join-Path (Split-Path $RepoRoot -Parent) "Rocx-Pro\benchmark\load-test-summary.json"
}
if (-not $OutJson) {
    $OutJson = Join-Path $PSScriptRoot "benchmark-data.json"
}

$RocxCli = Join-Path $RepoRoot "target\release\rocx-cli.exe"
$RocxWorker = Join-Path $RepoRoot "target\release\rocx-sandbox-worker.exe"
$RocxGui = Join-Path $RepoRoot "target\release\rocx.exe"
$Soffice = "C:\Program Files\LibreOffice\program\soffice.com"
$EuroOfficeDir = "C:\Program Files\Euro-Office"
$LibreOfficeDir = "C:\Program Files\LibreOffice"

if (-not (Test-Path $RocxCli)) { throw "rocx-cli.exe not found at $RocxCli" }
if (-not (Test-Path $Soffice)) { throw "soffice.com not found at $Soffice" }

function Get-DirBytes([string]$dir) {
    if (-not (Test-Path $dir)) { return $null }
    $sum = (Get-ChildItem -Path $dir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    return [int64]$sum
}

function Format-CliArgs([string[]]$argList) {
    return ($argList | ForEach-Object {
        if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ }
    }) -join ' '
}

function Measure-ProcessRun {
    param(
        [string]$Exe,
        [string[]]$ArgList,
        [string[]]$CompanionNames = @()
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = Format-CliArgs $ArgList
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true

    $existingCompanions = @{}
    foreach ($name in $CompanionNames) {
        Get-Process -Name $name -ErrorAction SilentlyContinue | ForEach-Object { $existingCompanions[$_.Id] = $true }
    }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = [System.Diagnostics.Process]::Start($psi)
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()

    [int64]$peakBytes = 0
    while (-not $proc.HasExited) {
        try {
            $proc.Refresh()
            if ($proc.PeakWorkingSet64 -gt $peakBytes) { $peakBytes = $proc.PeakWorkingSet64 }
        } catch {}
        foreach ($name in $CompanionNames) {
            Get-Process -Name $name -ErrorAction SilentlyContinue | Where-Object { -not $existingCompanions.ContainsKey($_.Id) } | ForEach-Object {
                try {
                    if ($_.PeakWorkingSet64 -gt $peakBytes) { $peakBytes = $_.PeakWorkingSet64 }
                } catch {}
            }
        }
        Start-Sleep -Milliseconds 10
    }
    $proc.WaitForExit()
    $sw.Stop()
    try {
        $proc.Refresh()
        if ($proc.PeakWorkingSet64 -gt $peakBytes) { $peakBytes = $proc.PeakWorkingSet64 }
    } catch {}
    $out = $stdoutTask.GetAwaiter().GetResult()
    $err = $stderrTask.GetAwaiter().GetResult()
    $exitCode = $proc.ExitCode
    $proc.Dispose()

    if ($exitCode -ne 0) {
        throw "Command failed (exit $exitCode): $Exe $($psi.Arguments)`nSTDERR: $err`nSTDOUT: $out"
    }

    return [ordered]@{
        elapsedMs = [Math]::Round($sw.Elapsed.TotalMilliseconds, 2)
        peakRamMb = if ($peakBytes -gt 0) { [Math]::Round($peakBytes / 1MB, 1) } else { $null }
    }
}

function Get-Stats([double[]]$values) {
    $sorted = $values | Sort-Object
    $n = $sorted.Count
    $min = $sorted[0]
    $max = $sorted[$n - 1]
    $mid = if ($n % 2 -eq 1) { $sorted[[int]($n / 2)] } else { ($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2.0 }
    $p95Idx = [Math]::Min($n - 1, [int][Math]::Ceiling(0.95 * $n) - 1)
    $p95 = $sorted[$p95Idx]
    $avg = ($sorted | Measure-Object -Average).Average
    return [ordered]@{
        minMs = [Math]::Round($min, 2)
        medianMs = [Math]::Round($mid, 2)
        avgMs = [Math]::Round($avg, 2)
        p95Ms = [Math]::Round($p95, 2)
        maxMs = [Math]::Round($max, 2)
    }
}

function Run-BenchCase {
    param(
        [string]$Id,
        [string]$Label,
        [string]$Engine,
        [int]$Iterations,
        [scriptblock]$Action
    )
    # 1 warmup iteration
    $null = & $Action 0
    $times = New-Object System.Collections.Generic.List[double]
    $rams = New-Object System.Collections.Generic.List[double]
    for ($i = 1; $i -le $Iterations; $i++) {
        $m = & $Action $i
        $times.Add([double]$m.elapsedMs)
        if ($null -ne $m.peakRamMb) { $rams.Add([double]$m.peakRamMb) }
    }
    $stats = Get-Stats $times.ToArray()
    $peakRam = if ($rams.Count -gt 0) { [Math]::Round(($rams | Measure-Object -Maximum).Maximum, 1) } else { $null }
    Write-Host ("  [{0}] {1} ({2} iters): median={3} ms, min={4} ms, p95={5} ms, peakRAM={6} MB" -f $Engine, $Label, $Iterations, $stats.medianMs, $stats.minMs, $stats.p95Ms, $peakRam)
    return [ordered]@{
        id = $Id
        label = $Label
        engine = $Engine
        iterations = $Iterations
        minMs = $stats.minMs
        medianMs = $stats.medianMs
        avgMs = $stats.avgMs
        p95Ms = $stats.p95Ms
        maxMs = $stats.maxMs
        peakRamMb = $peakRam
    }
}

$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os = Get-CimInstance Win32_OperatingSystem
$cs = Get-CimInstance Win32_ComputerSystem
$rustVer = (& rustc --version).Trim()
$rocxCliVer = (& $RocxCli --version).Trim()
$loVer = (& $Soffice --headless --version 2>&1 | Out-String).Trim()

$envInfo = [ordered]@{
    capturedAtUtc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    os = "$($os.Caption.Trim()) ($($os.Version))"
    cpu = $cpu.Name.Trim()
    logicalCores = [int]$cs.NumberOfLogicalProcessors
    ramGb = [Math]::Round([double]$cs.TotalPhysicalMemory / 1GB, 1)
    rustc = $rustVer
    rocxCliVersion = $rocxCliVer
    libreOfficeVersion = $loVer
}

$cliBytes = (Get-Item $RocxCli).Length
$workerBytes = (Get-Item $RocxWorker).Length
$guiBytes = (Get-Item $RocxGui).Length
$loBytes = Get-DirBytes $LibreOfficeDir
$eoBytes = Get-DirBytes $EuroOfficeDir

$footprint = @(
    [ordered]@{ name = "rocx-cli.exe"; category = "Rocx Headless CLI"; bytes = $cliBytes; mb = [Math]::Round($cliBytes / 1MB, 2) },
    [ordered]@{ name = "rocx-sandbox-worker.exe"; category = "Rocx Sandbox Worker"; bytes = $workerBytes; mb = [Math]::Round($workerBytes / 1MB, 2) },
    [ordered]@{ name = "rocx-cli + rocx-sandbox-worker"; category = "Rocx Headless Total"; bytes = ($cliBytes + $workerBytes); mb = [Math]::Round(($cliBytes + $workerBytes) / 1MB, 2) },
    [ordered]@{ name = "rocx.exe"; category = "Rocx Desktop Editor"; bytes = $guiBytes; mb = [Math]::Round($guiBytes / 1MB, 2) },
    [ordered]@{ name = "LibreOffice (installed)"; category = "Reference Suite"; bytes = $loBytes; mb = [Math]::Round($loBytes / 1MB, 1) }
)
if ($null -ne $eoBytes) {
    $footprint += [ordered]@{ name = "Euro-Office (installed)"; category = "Reference Suite"; bytes = $eoBytes; mb = [Math]::Round($eoBytes / 1MB, 1) }
}

$tempBench = Join-Path $env:TEMP ("rocx-bench-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force -Path $tempBench | Out-Null

$benchRuns = @()
$docSmall = Join-Path $RepoRoot "fixtures\fidelity\02-tables-merges-borders.docx"
$docMulti = Join-Path $RepoRoot "fixtures\fidelity\04-headers-footers-multipage.docx"
$docLarge = Join-Path $RepoRoot "fixtures\fidelity\Office Open XML Part 1 - Fundamentals.docx"

try {
    Write-Output "Running headless CLI benchmarks..."

    $benchRuns += Run-BenchCase -Id "version" -Label "Cold-start --version" -Engine "rocx-cli" -Iterations 5 -Action {
        param($idx)
        Measure-ProcessRun -Exe $RocxCli -ArgList @("--version")
    }
    $benchRuns += Run-BenchCase -Id "version" -Label "Cold-start --version" -Engine "LibreOffice" -Iterations 5 -Action {
        param($idx)
        $prof = Join-Path $tempBench "lo-ver-$idx"
        $profUri = "file:///" + ($prof -replace '\\', '/')
        New-Item -ItemType Directory -Force -Path $prof | Out-Null
        try {
            Measure-ProcessRun -Exe $Soffice -ArgList @("--headless", "-env:UserInstallation=$profUri", "--version") -CompanionNames @("soffice.bin")
        } finally {
            Remove-Item -Recurse -Force -Path $prof -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "small-pdf" -Label "Small tables DOCX -> PDF (1 page)" -Engine "rocx-cli" -Iterations 5 -Action {
        param($idx)
        $out = Join-Path $tempBench "rocx-small-$idx.pdf"
        try {
            Measure-ProcessRun -Exe $RocxCli -ArgList @("convert", $docSmall, $out, "--to", "pdf", "--json") -CompanionNames @("rocx-sandbox-worker")
        } finally {
            Remove-Item -Force -Path $out -ErrorAction SilentlyContinue
        }
    }
    $benchRuns += Run-BenchCase -Id "small-pdf" -Label "Small tables DOCX -> PDF (1 page)" -Engine "LibreOffice" -Iterations 5 -Action {
        param($idx)
        $prof = Join-Path $tempBench "lo-small-prof-$idx"
        $outDir = Join-Path $tempBench "lo-small-out-$idx"
        $profUri = "file:///" + ($prof -replace '\\', '/')
        New-Item -ItemType Directory -Force -Path $prof, $outDir | Out-Null
        try {
            Measure-ProcessRun -Exe $Soffice -ArgList @("--headless", "--norestore", "--nolockcheck", "-env:UserInstallation=$profUri", "--convert-to", "pdf", "--outdir", $outDir, $docSmall) -CompanionNames @("soffice.bin")
        } finally {
            Remove-Item -Recurse -Force -Path $prof, $outDir -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "multi-pdf" -Label "Multi-page DOCX -> PDF (headers/footers)" -Engine "rocx-cli" -Iterations 5 -Action {
        param($idx)
        $out = Join-Path $tempBench "rocx-multi-$idx.pdf"
        try {
            Measure-ProcessRun -Exe $RocxCli -ArgList @("convert", $docMulti, $out, "--to", "pdf", "--json") -CompanionNames @("rocx-sandbox-worker")
        } finally {
            Remove-Item -Force -Path $out -ErrorAction SilentlyContinue
        }
    }
    $benchRuns += Run-BenchCase -Id "multi-pdf" -Label "Multi-page DOCX -> PDF (headers/footers)" -Engine "LibreOffice" -Iterations 5 -Action {
        param($idx)
        $prof = Join-Path $tempBench "lo-multi-prof-$idx"
        $outDir = Join-Path $tempBench "lo-multi-out-$idx"
        $profUri = "file:///" + ($prof -replace '\\', '/')
        New-Item -ItemType Directory -Force -Path $prof, $outDir | Out-Null
        try {
            Measure-ProcessRun -Exe $Soffice -ArgList @("--headless", "--norestore", "--nolockcheck", "-env:UserInstallation=$profUri", "--convert-to", "pdf", "--outdir", $outDir, $docMulti) -CompanionNames @("soffice.bin")
        } finally {
            Remove-Item -Recurse -Force -Path $prof, $outDir -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "large-pdf" -Label "182-page OOXML Spec DOCX -> PDF (35,983 words)" -Engine "rocx-cli" -Iterations 3 -Action {
        param($idx)
        $out = Join-Path $tempBench "rocx-large-$idx.pdf"
        try {
            Measure-ProcessRun -Exe $RocxCli -ArgList @("convert", $docLarge, $out, "--to", "pdf", "--json") -CompanionNames @("rocx-sandbox-worker")
        } finally {
            Remove-Item -Force -Path $out -ErrorAction SilentlyContinue
        }
    }
    $benchRuns += Run-BenchCase -Id "large-pdf" -Label "182-page OOXML Spec DOCX -> PDF (35,983 words)" -Engine "LibreOffice" -Iterations 3 -Action {
        param($idx)
        $prof = Join-Path $tempBench "lo-large-prof-$idx"
        $outDir = Join-Path $tempBench "lo-large-out-$idx"
        $profUri = "file:///" + ($prof -replace '\\', '/')
        New-Item -ItemType Directory -Force -Path $prof, $outDir | Out-Null
        try {
            Measure-ProcessRun -Exe $Soffice -ArgList @("--headless", "--norestore", "--nolockcheck", "-env:UserInstallation=$profUri", "--convert-to", "pdf", "--outdir", $outDir, $docLarge) -CompanionNames @("soffice.bin")
        } finally {
            Remove-Item -Recurse -Force -Path $prof, $outDir -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "large-html" -Label "182-page OOXML Spec DOCX -> HTML" -Engine "rocx-cli" -Iterations 3 -Action {
        param($idx)
        $out = Join-Path $tempBench "rocx-large-$idx.html"
        try {
            Measure-ProcessRun -Exe $RocxCli -ArgList @("convert", $docLarge, $out, "--to", "html", "--json") -CompanionNames @("rocx-sandbox-worker")
        } finally {
            Remove-Item -Force -Path $out -ErrorAction SilentlyContinue
        }
    }
    $benchRuns += Run-BenchCase -Id "large-html" -Label "182-page OOXML Spec DOCX -> HTML" -Engine "LibreOffice" -Iterations 3 -Action {
        param($idx)
        $prof = Join-Path $tempBench "lo-html-prof-$idx"
        $outDir = Join-Path $tempBench "lo-html-out-$idx"
        $profUri = "file:///" + ($prof -replace '\\', '/')
        New-Item -ItemType Directory -Force -Path $prof, $outDir | Out-Null
        try {
            Measure-ProcessRun -Exe $Soffice -ArgList @("--headless", "--norestore", "--nolockcheck", "-env:UserInstallation=$profUri", "--convert-to", "html", "--outdir", $outDir, $docLarge) -CompanionNames @("soffice.bin")
        } finally {
            Remove-Item -Recurse -Force -Path $prof, $outDir -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "large-md" -Label "182-page OOXML Spec DOCX -> Markdown" -Engine "rocx-cli" -Iterations 3 -Action {
        param($idx)
        $out = Join-Path $tempBench "rocx-large-$idx.md"
        try {
            Measure-ProcessRun -Exe $RocxCli -ArgList @("convert", $docLarge, $out, "--to", "md", "--json") -CompanionNames @("rocx-sandbox-worker")
        } finally {
            Remove-Item -Force -Path $out -ErrorAction SilentlyContinue
        }
    }

    $benchRuns += Run-BenchCase -Id "large-inspect" -Label "182-page OOXML Spec inspect --summary --json" -Engine "rocx-cli" -Iterations 5 -Action {
        param($idx)
        Measure-ProcessRun -Exe $RocxCli -ArgList @("inspect", $docLarge, "--summary", "--json") -CompanionNames @("rocx-sandbox-worker")
    }
} finally {
    Remove-Item -Recurse -Force -Path $tempBench -ErrorAction SilentlyContinue
}

$fidelitySection = $null
if (Test-Path $FidelityReportJson) {
    $rawFid = Get-Content -Raw -Path $FidelityReportJson -Encoding UTF8 | ConvertFrom-Json
    $casesOut = @()
    foreach ($c in $rawFid.cases) {
        $casesOut += [ordered]@{
            key = $c.key
            fixture = $c.fixture
            engine = $c.engine
            mode = $c.mode
            verdict = $c.verdict
            durationMs = $c.duration_ms
            pagesBase = if ($c.visual) { $c.visual.baseline_pages } else { $null }
            pagesRt = if ($c.visual) { $c.visual.roundtrip_pages } else { $null }
            minSsim = if ($c.visual) { [Math]::Round([double]$c.visual.min_ssim, 6) } else { $null }
            maxPixelDiffPct = if ($c.visual) { [Math]::Round([double]$c.visual.max_pixel_diff_pct, 4) } else { $null }
            minTextSim = if ($c.visual) { [Math]::Round([double]$c.visual.min_text_similarity, 6) } else { $null }
            newSchemaErrors = if ($c.schema) { $c.schema.new_errors } else { $null }
            missingParts = if ($c.structural) { $c.structural.retention.missing_parts.Count } else { $null }
            semanticDiffs = if ($c.structural -and $c.structural.ooxml) { $c.structural.ooxml.semantic_diff_count } else { $null }
        }
    }
    $fidelitySection = [ordered]@{
        totalCases = $rawFid.total_cases
        passed = $rawFid.passed
        skipped = $rawFid.skipped
        failed = $rawFid.failed
        regressed = $rawFid.regressed
        cases = $casesOut
    }
}

$corpusSection = $null
if (Test-Path $CorpusSummaryJson) {
    $corpusSection = Get-Content -Raw -Path $CorpusSummaryJson -Encoding UTF8 | ConvertFrom-Json
}

$payload = [ordered]@{
    environment = $envInfo
    footprint = $footprint
    cliBenchmarks = $benchRuns
    fidelity = $fidelitySection
    corpus = $corpusSection
}

$jsonOut = $payload | ConvertTo-Json -Depth 10
[System.IO.File]::WriteAllText($OutJson, $jsonOut, [System.Text.UTF8Encoding]::new($false))
Write-Output "Wrote benchmark data to $OutJson"

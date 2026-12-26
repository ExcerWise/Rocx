using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

namespace Rocx.WordExporter
{
    /// <summary>
    /// Manages a dedicated hidden Microsoft Word STA COM host for multi-stage benchmark measurements.
    /// </summary>
    internal sealed class WordBenchmarkHost : IDisposable
    {
        private const int WdFormatDocumentDefault = 16;
        private const int WdFormatPdf             = 17;
        private const int WdDoNotSaveChanges      = 0;
        private const int WdStatisticPages        = 2;
        private const int DefaultMaxExports       = 100;
        private const int DefaultDialogGraceMs    = 5000;
        private const string DummyPassword        = "__rocx_no_password__";

        private dynamic? wordApp;
        private int? wordPid;
        private string? wordVersion;
        private int processedCount;

        /// <summary>
        /// Gets the OS PID of the managed WINWORD.EXE process, if running.
        /// </summary>
        public int? WordPid => wordPid;

        /// <summary>
        /// Gets the detected Microsoft Word version and build string, if known.
        /// </summary>
        public string? WordVersion => wordVersion;

        /// <summary>
        /// Eagerly starts and warms the underlying hidden Microsoft Word instance.
        /// </summary>
        public void Start()
        {
            EnsureStarted();
        }

        /// <summary>
        /// Runs the requested Open, optional pagination, Save DOCX, Export PDF, and Close stages on one file.
        /// </summary>
        /// <param name="request">Benchmark request describing paths and control options.</param>
        /// <returns>A populated <see cref="BenchmarkResponse"/> with per-stage timings and outcome.</returns>
        public BenchmarkResponse Execute(BenchmarkRequest request)
        {
            if (string.IsNullOrWhiteSpace(request.Input))
            {
                return BenchmarkResponse.Failure(
                    BenchmarkOutcomes.ComError,
                    "benchmark request missing input path",
                    wordPid,
                    wordVersion);
            }

            string fullInput = Path.GetFullPath(request.Input);

            if (!File.Exists(fullInput))
            {
                return BenchmarkResponse.Failure(
                    BenchmarkOutcomes.UnsupportedOrCorrupt,
                    $"input file not found: {fullInput}",
                    wordPid,
                    wordVersion);
            }

            bool allowRecycle = request.AllowRecycle ?? true;
            int maxExports = Math.Max(1, request.MaxExportsPerInstance ?? DefaultMaxExports);
            int dialogGraceMs = request.DialogGraceMs ?? DefaultDialogGraceMs;
            bool recycled = false;
            double? recycleMs = null;

            if (allowRecycle && wordApp != null && processedCount >= maxExports)
            {
                Stopwatch recycleWatch = Stopwatch.StartNew();

                ShutdownInstance();
                EnsureStarted();
                recycleWatch.Stop();

                recycled  = true;
                recycleMs = RoundMs(recycleWatch.Elapsed.TotalMilliseconds);
            }
            else if (wordApp == null)
            {
                try
                {
                    EnsureStarted();
                }
                catch (Exception ex)
                {
                    return BenchmarkResponse.Failure(
                        BenchmarkOutcomes.ComError,
                        ex.Message,
                        wordPid,
                        wordVersion);
                }
            }

            BenchmarkResponse response = RunTimedStages(request, fullInput, dialogGraceMs);

            response.Recycled  = recycled;
            response.RecycleMs = recycleMs;

            return response;
        }

        /// <inheritdoc />
        public void Dispose()
        {
            ShutdownInstance();
        }

        private BenchmarkResponse RunTimedStages(
            BenchmarkRequest request,
            string fullInput,
            int dialogGraceMs)
        {
            BenchmarkResponse resp = new BenchmarkResponse
            {
                WordPid     = wordPid,
                WordVersion = wordVersion,
            };

            processedCount++;

            using WordDialogWatchdog? watchdog = wordPid.HasValue
                ? new WordDialogWatchdog(wordPid.Value, dialogGraceMs)
                : null;

            dynamic? doc = null;

            try
            {
                Stopwatch openWatch = Stopwatch.StartNew();

                doc = OpenDocumentSilent(fullInput);
                openWatch.Stop();
                resp.OpenMs = RoundMs(openWatch.Elapsed.TotalMilliseconds);

                if (doc == null)
                {
                    resp.Outcome = BenchmarkOutcomes.UnsupportedOrCorrupt;
                    resp.Error   = $"Word returned null document for {fullInput}";

                    return resp;
                }

                if (request.MeasurePaginate == true)
                {
                    MeasurePagination(doc, resp);
                }

                if (!string.IsNullOrWhiteSpace(request.OutDocx))
                {
                    resp.SaveDocxMs = SaveStage(doc, request.OutDocx, WdFormatDocumentDefault);
                }

                if (!string.IsNullOrWhiteSpace(request.OutPdf))
                {
                    resp.ExportPdfMs = SaveStage(doc, request.OutPdf, WdFormatPdf);
                }

                Stopwatch closeWatch = Stopwatch.StartNew();

                CloseDocument(doc);
                doc = null;
                closeWatch.Stop();
                resp.CloseMs = RoundMs(closeWatch.Elapsed.TotalMilliseconds);

                CaptureProcessMemory(resp);
                resp.Ok      = true;
                resp.Outcome = BenchmarkOutcomes.Ok;

                return resp;
            }
            catch (Exception ex)
            {
                HandleStageException(ex, watchdog, resp);

                return resp;
            }
            finally
            {
                if (doc != null)
                {
                    CloseDocument(doc);
                }
            }
        }

        private dynamic? OpenDocumentSilent(string fullInput)
        {
            return wordApp!.Documents.OpenNoRepairDialog(
                fullInput,
                false,
                true,
                false,
                DummyPassword,
                DummyPassword,
                false,
                DummyPassword,
                DummyPassword,
                0,
                0,
                false,
                false,
                0,
                true);
        }

        private static void MeasurePagination(dynamic doc, BenchmarkResponse resp)
        {
            Stopwatch watch = Stopwatch.StartNew();
            object stats = doc.ComputeStatistics(WdStatisticPages, false);

            watch.Stop();
            resp.PaginateMs    = RoundMs(watch.Elapsed.TotalMilliseconds);
            resp.WordPageCount = Convert.ToInt32(stats);
        }

        private static double SaveStage(dynamic doc, string outputPath, int wdFormat)
        {
            string fullOutput = Path.GetFullPath(outputPath);
            string? outDir = Path.GetDirectoryName(fullOutput);

            if (!string.IsNullOrEmpty(outDir))
            {
                Directory.CreateDirectory(outDir);
            }

            if (File.Exists(fullOutput))
            {
                File.Delete(fullOutput);
            }

            Stopwatch watch = Stopwatch.StartNew();

            doc.SaveAs2(fullOutput, wdFormat);
            watch.Stop();

            FileInfo info = new FileInfo(fullOutput);

            if (!info.Exists || info.Length == 0)
            {
                throw new IOException($"Word produced missing or empty output at {fullOutput}");
            }

            return RoundMs(watch.Elapsed.TotalMilliseconds);
        }

        private void HandleStageException(
            Exception ex,
            WordDialogWatchdog? watchdog,
            BenchmarkResponse resp)
        {
            if (watchdog != null && watchdog.WasTriggered)
            {
                resp.Outcome     = watchdog.DetectedOutcome ?? BenchmarkOutcomes.ModalBlocked;
                resp.DialogTitle = watchdog.DialogTitle;
                resp.Error       = $"blocking modal dialog terminated: {watchdog.DialogTitle}";
                ShutdownInstance();

                return;
            }

            if (ex is COMException comEx)
            {
                resp.Outcome = WordOutcomeClassifier.ClassifyComException(comEx);
                resp.Error   = $"{comEx.Message} (0x{comEx.HResult:X8})";

                if (ShouldResetWord(comEx))
                {
                    ShutdownInstance();
                }

                return;
            }

            resp.Outcome = BenchmarkOutcomes.ComError;
            resp.Error   = ex.Message;

            ShutdownInstance();
        }

        private static bool ShouldResetWord(COMException ex)
        {
            int hr = ex.HResult;
            string msg = ex.Message ?? string.Empty;

            if (hr == unchecked((int)0x800706BA)
                || hr == unchecked((int)0x800706BE)
                || hr == unchecked((int)0x80010108)
                || hr == unchecked((int)0x80010105)
                || hr == unchecked((int)0x800A13E9))
            {
                return true;
            }

            return msg.Contains("not enough memory", StringComparison.OrdinalIgnoreCase)
                || msg.Contains("insufficient memory", StringComparison.OrdinalIgnoreCase)
                || msg.Contains("NORMAL.DOTM", StringComparison.OrdinalIgnoreCase)
                || msg.Contains("Command failed", StringComparison.OrdinalIgnoreCase);
        }

        private void CaptureProcessMemory(BenchmarkResponse resp)
        {
            if (!wordPid.HasValue)
            {
                return;
            }

            try
            {
                using Process proc = Process.GetProcessById(wordPid.Value);

                proc.Refresh();
                resp.WorkingSetBytes     = proc.WorkingSet64;
                resp.PeakWorkingSetBytes = proc.PeakWorkingSet64;
            }
            catch
            {
            }
        }

        private static void CloseDocument(dynamic doc)
        {
            try
            {
                doc.Close(WdDoNotSaveChanges);
            }
            catch
            {
            }

            try
            {
                Marshal.ReleaseComObject(doc);
            }
            catch
            {
            }
        }

        private void EnsureStarted()
        {
            if (wordApp != null)
            {
                return;
            }

            if (!OperatingSystem.IsWindows())
            {
                throw new PlatformNotSupportedException("Word COM automation is only supported on Windows");
            }

            Type? wordType = Type.GetTypeFromProgID("Word.Application");

            if (wordType == null)
            {
                throw new InvalidOperationException("Word.Application COM ProgID is not registered");
            }

            HashSet<int> beforePids = SnapshotWinwordPids();
            dynamic instance = Activator.CreateInstance(wordType)
                ?? throw new InvalidOperationException("Failed to create Word.Application COM instance");

            wordApp        = instance;
            processedCount = 0;

            try
            {
                instance.Visible                 = false;
                instance.DisplayAlerts           = 0;
                instance.AutomationSecurity      = 3;
                instance.Options.SaveNormalPrompt = false;
                wordPid                          = ResolveSpawnedPid(instance, beforePids);
                wordVersion                      = ReadWordVersion(instance);
                WarmUpInstance(instance);
            }
            catch
            {
                ShutdownInstance();

                throw;
            }
        }

        private static string? ReadWordVersion(dynamic instance)
        {
            try
            {
                string ver = Convert.ToString(instance.Version) ?? string.Empty;
                string build = Convert.ToString(instance.Build) ?? string.Empty;

                if (string.IsNullOrEmpty(ver))
                {
                    return null;
                }

                return string.IsNullOrEmpty(build) ? ver : $"{ver} ({build})";
            }
            catch
            {
                return null;
            }
        }

        private static void WarmUpInstance(dynamic instance)
        {
            string warmupPdf = Path.Combine(
                Path.GetTempPath(),
                $"rocx-word-bench-warmup-{Environment.ProcessId}.pdf");
            dynamic? doc = null;

            try
            {
                doc = instance.Documents.Add();

                if (doc != null)
                {
                    doc.SaveAs2(warmupPdf, WdFormatPdf);
                }
            }
            catch
            {
            }
            finally
            {
                if (doc != null)
                {
                    CloseDocument(doc);
                }

                try
                {
                    if (File.Exists(warmupPdf))
                    {
                        File.Delete(warmupPdf);
                    }
                }
                catch
                {
                }
            }
        }

        private void ShutdownInstance()
        {
            int? pid = wordPid;

            if (wordApp != null)
            {
                try
                {
                    wordApp.Quit(WdDoNotSaveChanges);
                }
                catch
                {
                }

                try
                {
                    Marshal.ReleaseComObject(wordApp);
                }
                catch
                {
                }

                wordApp = null;
            }

            wordPid        = null;
            processedCount = 0;

            if (pid.HasValue)
            {
                EnsureProcessExited(pid.Value);
            }
        }

        private static HashSet<int> SnapshotWinwordPids()
        {
            HashSet<int> pids = new HashSet<int>();

            foreach (Process proc in Process.GetProcessesByName("WINWORD"))
            {
                using (proc)
                {
                    pids.Add(proc.Id);
                }
            }

            return pids;
        }

        private static int? ResolveSpawnedPid(dynamic instance, HashSet<int> beforePids)
        {
            int? byWindow = TryResolvePidByCaption(instance);

            if (byWindow.HasValue)
            {
                return byWindow;
            }

            foreach (Process proc in Process.GetProcessesByName("WINWORD"))
            {
                using (proc)
                {
                    if (!beforePids.Contains(proc.Id))
                    {
                        return proc.Id;
                    }
                }
            }

            return null;
        }

        private static int? TryResolvePidByCaption(dynamic instance)
        {
            string marker = $"RocxWordBench-{Guid.NewGuid():N}";

            try
            {
                string prevCaption = (string)instance.Caption;

                instance.Caption = marker;
                IntPtr hwnd = FindWindow("OpusApp", marker);
                instance.Caption = prevCaption;

                if (hwnd != IntPtr.Zero)
                {
                    GetWindowThreadProcessId(hwnd, out uint pid);

                    if (pid != 0)
                    {
                        return unchecked((int)pid);
                    }
                }
            }
            catch
            {
            }

            return null;
        }

        private static void EnsureProcessExited(int pid)
        {
            try
            {
                using Process proc = Process.GetProcessById(pid);

                if (!proc.WaitForExit(3000))
                {
                    proc.Kill(entireProcessTree: true);
                    proc.WaitForExit(2000);
                }
            }
            catch
            {
            }
        }

        private static double RoundMs(double value)
        {
            return Math.Round(value, 3);
        }

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    }
}

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Threading;

namespace Rocx.WordExporter
{
    /// <summary>
    /// Exports documents to PDF using local Microsoft Word COM automation on an STA thread.
    /// </summary>
    internal static class Program
    {
        private const int WdFormatPdf = 17;
        private const int WdDoNotSaveChanges = 0;
        private const int MaxExportsPerInstance = 100;

        /// <summary>
        /// Entry point supporting one-shot (&lt;input&gt; &lt;output-pdf&gt;) and persistent (--serve) modes.
        /// </summary>
        /// <param name="args">Command-line arguments.</param>
        /// <returns>Zero on success; non-zero on invalid usage or fatal startup errors.</returns>
        [STAThread]
        public static int Main(string[] args)
        {
            Console.InputEncoding = new UTF8Encoding(false);
            Console.OutputEncoding = new UTF8Encoding(false);

            if (args.Length >= 1 && args[0] == "--serve")
            {
                bool suppressPdfWarning = false;
                bool benchmarkMode = false;

                for (int i = 1; i < args.Length; i++)
                {
                    if (args[i] == "--suppress-pdf-warning")
                    {
                        suppressPdfWarning = true;
                    }
                    else if (args[i] == "--benchmark")
                    {
                        benchmarkMode = true;
                    }
                    else
                    {
                        Console.Error.WriteLine("Usage: WordExporter <input-path> <output-pdf> | WordExporter --serve [--benchmark] [--suppress-pdf-warning]");

                        return 2;
                    }
                }

                if (benchmarkMode)
                {
                    return RunBenchmarkServer(suppressPdfWarning);
                }

                return RunServer(suppressPdfWarning);
            }

            if (args.Length == 2 && !args[0].StartsWith("--", StringComparison.Ordinal))
            {
                return RunOneShot(args[0], args[1]);
            }

            Console.Error.WriteLine("Usage: WordExporter <input-path> <output-pdf> | WordExporter --serve");

            return 2;
        }

        private static int RunOneShot(string inputPath, string outputPath)
        {
            if (!File.Exists(inputPath))
            {
                Console.Error.WriteLine($"Input file not found: {inputPath}");

                return 3;
            }

            using WordComHost host = new WordComHost();

            try
            {
                host.EnsureStarted();
                host.ExportToPdf(inputPath, outputPath);

                return 0;
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine($"Word export failed: {ex.Message}");

                return 4;
            }
        }

        private static int RunBenchmarkServer(bool suppressPdfWarning)
        {
            using WordRegistryGuard? registryGuard = suppressPdfWarning
                ? WordRegistryGuard.TryActivateWindows()
                : null;
            using WordBenchmarkHost benchHost = new WordBenchmarkHost();

            try
            {
                benchHost.Start();
            }
            catch (Exception ex)
            {
                WriteStartup(false, null, ex.Message);

                return 4;
            }

            WriteStartup(true, benchHost.WordPid, null);

            string? line;

            while ((line = Console.ReadLine()) != null)
            {
                if (string.IsNullOrWhiteSpace(line))
                {
                    continue;
                }

                HandleBenchmarkLine(benchHost, line);
            }

            return 0;
        }

        private static void HandleBenchmarkLine(WordBenchmarkHost benchHost, string line)
        {
            BenchmarkRequest? parsed = null;

            try
            {
                parsed = WordOutcomeClassifier.ParseRequest(line);
            }
            catch (Exception ex)
            {
                BenchmarkResponse invalid = BenchmarkResponse.Failure(
                    BenchmarkOutcomes.ComError,
                    $"invalid request JSON: {ex.Message}",
                    benchHost.WordPid,
                    benchHost.WordVersion);

                Console.WriteLine(WordOutcomeClassifier.SerializeResponse(invalid));
                Console.Out.Flush();

                return;
            }

            if (parsed == null)
            {
                BenchmarkResponse empty = BenchmarkResponse.Failure(
                    BenchmarkOutcomes.ComError,
                    "benchmark request JSON was null",
                    benchHost.WordPid,
                    benchHost.WordVersion);

                Console.WriteLine(WordOutcomeClassifier.SerializeResponse(empty));
                Console.Out.Flush();

                return;
            }

            BenchmarkResponse resp = benchHost.Execute(parsed);

            Console.WriteLine(WordOutcomeClassifier.SerializeResponse(resp));
            Console.Out.Flush();
        }

        private static int RunServer(bool suppressPdfWarning)
        {
            using WordRegistryGuard? registryGuard = suppressPdfWarning
                ? WordRegistryGuard.TryActivateWindows()
                : null;
            using WordComHost host = new WordComHost();
            using WordBenchmarkHost benchHost = new WordBenchmarkHost();

            try
            {
                host.EnsureStarted();
            }
            catch (Exception ex)
            {
                WriteStartup(false, null, ex.Message);

                return 4;
            }

            WriteStartup(true, host.WordPid, null);

            string? line;

            while ((line = Console.ReadLine()) != null)
            {
                if (string.IsNullOrWhiteSpace(line))
                {
                    continue;
                }

                DispatchServeLine(host, benchHost, line);
            }

            return 0;
        }

        private static void DispatchServeLine(
            WordComHost host,
            WordBenchmarkHost benchHost,
            string line)
        {
            BenchmarkRequest? parsed = null;

            try
            {
                parsed = WordOutcomeClassifier.ParseRequest(line);
            }
            catch (Exception ex)
            {
                WriteResponse(false, $"invalid request JSON: {ex.Message}", host.WordPid);

                return;
            }

            if (parsed != null && WordOutcomeClassifier.IsBenchmarkRequest(parsed))
            {
                host.Dispose();

                BenchmarkResponse benchResp = benchHost.Execute(parsed);

                Console.WriteLine(WordOutcomeClassifier.SerializeResponse(benchResp));
                Console.Out.Flush();

                return;
            }

            HandleServeRequest(host, line);
        }

        private static void HandleServeRequest(WordComHost host, string line)
        {
            ExportRequest? req = null;

            try
            {
                req = JsonSerializer.Deserialize(line, ExporterJsonContext.Default.ExportRequest);
            }
            catch (Exception ex)
            {
                WriteResponse(false, $"invalid request JSON: {ex.Message}", host.WordPid);

                return;
            }

            if (req == null || string.IsNullOrWhiteSpace(req.Input) || string.IsNullOrWhiteSpace(req.Output))
            {
                WriteResponse(false, "request must include non-empty input and output paths", host.WordPid);

                return;
            }

            try
            {
                bool allowRecycle = req.AllowRecycle ?? true;

                host.ExportToPdf(req.Input, req.Output, allowRecycle);
                WriteResponse(true, null, host.WordPid);
            }
            catch (Exception ex)
            {
                WriteResponse(false, ex.Message, host.WordPid);
            }
        }

        private static void WriteStartup(bool ready, int? wordPid, string? error)
        {
            StartupMessage msg = new StartupMessage(ready, wordPid, error);
            string json = JsonSerializer.Serialize(msg, ExporterJsonContext.Default.StartupMessage);
            Console.WriteLine(json);
            Console.Out.Flush();
        }

        private static void WriteResponse(bool ok, string? error, int? wordPid)
        {
            ExportResponse resp = new ExportResponse(ok, error, wordPid);
            string json = JsonSerializer.Serialize(resp, ExporterJsonContext.Default.ExportResponse);
            Console.WriteLine(json);
            Console.Out.Flush();
        }

        /// <summary>
        /// Manages a single hidden Microsoft Word COM instance and ensures deterministic teardown.
        /// </summary>
        private sealed class WordComHost : IDisposable
        {
            private dynamic? wordApp;
            private int? wordPid;
            private int exportCount;

            /// <summary>
            /// Gets the OS process identifier of the managed WINWORD.EXE instance, if known.
            /// </summary>
            public int? WordPid => wordPid;

            /// <summary>
            /// Ensures Word.Application is running and ready for export calls.
            /// </summary>
            public void EnsureStarted()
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

                wordApp = instance;
                exportCount = 0;

                try
                {
                    instance.Visible = false;
                    instance.DisplayAlerts = 0;
                    instance.AutomationSecurity = 3;
                    instance.Options.SaveNormalPrompt = false;
                    wordPid = ResolveSpawnedPid(instance, beforePids);
                    WarmUpWordInstance(instance);
                }
                catch
                {
                    ShutdownInstance();

                    throw;
                }
            }

            /// <summary>
            /// Runs a one-time blank document PDF export on a fresh Word instance to warm its font and printer metrics cache.
            /// </summary>
            /// <param name="instance">The newly launched Word.Application COM instance.</param>
            private static void WarmUpWordInstance(dynamic instance)
            {
                string warmupPdf = Path.Combine(
                    Path.GetTempPath(),
                    $"rocx-word-warmup-{Environment.ProcessId}.pdf");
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

            /// <summary>
            /// Opens <paramref name="inputPath"/> read-only without repair dialogs and saves PDF to <paramref name="outputPath"/>.
            /// </summary>
            /// <param name="inputPath">Full path to source .docx or .odt file.</param>
            /// <param name="outputPath">Full path to destination .pdf file.</param>
            /// <param name="allowRecycle">When true, allows proactive periodic recycling before opening the document.</param>
            public void ExportToPdf(string inputPath, string outputPath, bool allowRecycle = true)
            {
                if (allowRecycle && exportCount >= MaxExportsPerInstance)
                {
                    ShutdownInstance();
                }

                EnsureStarted();

                string fullInput = Path.GetFullPath(inputPath);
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

                ExecuteExportWithRecovery(fullInput, fullOutput);
            }

            /// <summary>
            /// Runs PDF export with busy retries and recycles the Word instance once if persistent busy/disconnect occurs.
            /// </summary>
            /// <param name="fullInput">Full path to source document.</param>
            /// <param name="fullOutput">Full path to destination PDF.</param>
            private void ExecuteExportWithRecovery(string fullInput, string fullOutput)
            {
                bool reusedInstance = exportCount > 0;

                try
                {
                    exportCount++;
                    RunExportWithBusyRetry(fullInput, fullOutput);
                }
                catch (COMException ex) when (IsRecoverableWordFault(ex, reusedInstance))
                {
                    RetryOnFreshWordInstance(fullInput, fullOutput);
                }
                catch (IOException) when (reusedInstance)
                {
                    RetryOnFreshWordInstance(fullInput, fullOutput);
                }
                catch (COMException ex) when (IsRpcDisconnected(ex) || IsPoisonedWordState(ex))
                {
                    ShutdownInstance();

                    throw;
                }
            }

            /// <summary>
            /// Recycles the Word COM process and retries the export once on a clean instance.
            /// </summary>
            /// <param name="fullInput">Full path to source document.</param>
            /// <param name="fullOutput">Full path to destination PDF.</param>
            private void RetryOnFreshWordInstance(string fullInput, string fullOutput)
            {
                ShutdownInstance();
                EnsureStarted();

                try
                {
                    exportCount++;
                    RunExportWithBusyRetry(fullInput, fullOutput);
                }
                catch (COMException retryEx) when (IsRpcDisconnected(retryEx) || IsPoisonedWordState(retryEx))
                {
                    ShutdownInstance();

                    throw;
                }
            }

            private void RunExportWithBusyRetry(string fullInput, string fullOutput)
            {
                const int maxAttempts = 5;

                for (int attempt = 1; attempt <= maxAttempts; attempt++)
                {
                    try
                    {
                        RunExportCore(fullInput, fullOutput);

                        return;
                    }
                    catch (COMException ex) when (IsTransientComBusy(ex) && attempt < maxAttempts)
                    {
                        Thread.Sleep(200 * attempt);
                    }
                }
            }

            private void RunExportCore(string fullInput, string fullOutput)
            {
                dynamic? doc = null;

                try
                {
                    doc = wordApp!.Documents.OpenNoRepairDialog(
                        fullInput,
                        false,
                        true,
                        false,
                        "__rocx_no_password__",
                        "__rocx_no_password__",
                        false,
                        "__rocx_no_password__",
                        "__rocx_no_password__");

                    if (doc == null)
                    {
                        throw new IOException($"Word returned null document opening {fullInput}");
                    }

                    doc.SaveAs2(fullOutput, WdFormatPdf);
                }
                finally
                {
                    if (doc != null)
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
                }

                FileInfo info = new FileInfo(fullOutput);

                if (!info.Exists || info.Length == 0)
                {
                    throw new IOException($"Word produced missing or empty PDF at {fullOutput}");
                }
            }

            /// <inheritdoc />
            public void Dispose()
            {
                ShutdownInstance();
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

                wordPid = null;
                exportCount = 0;

                if (pid.HasValue)
                {
                    EnsureProcessExited(pid.Value);
                }
            }

            /// <summary>
            /// Returns true when a Word COM failure should recycle the Word instance and retry once.
            /// </summary>
            /// <param name="ex">The COM exception thrown during export.</param>
            /// <param name="reusedInstance">Whether the failing Word instance had already handled earlier exports.</param>
            /// <returns>True if recycling Word and retrying is warranted.</returns>
            private static bool IsRecoverableWordFault(COMException ex, bool reusedInstance)
            {
                return IsTransientComBusy(ex)
                    || (reusedInstance && (IsRpcDisconnected(ex) || IsPoisonedWordState(ex)));
            }

            private static bool IsRpcDisconnected(COMException ex)
            {
                int hr = ex.HResult;

                return hr == unchecked((int)0x800706BA)
                    || hr == unchecked((int)0x800706BE)
                    || hr == unchecked((int)0x80010108)
                    || hr == unchecked((int)0x80010105);
            }

            /// <summary>
            /// Detects Word COM error messages indicating memory, font cache, global template, or open modal dialog poisoning.
            /// </summary>
            /// <param name="ex">The COM exception to inspect.</param>
            /// <returns>True when the active Word instance is poisoned and must be restarted.</returns>
            private static bool IsPoisonedWordState(COMException ex)
            {
                string msg = ex.Message ?? string.Empty;

                return msg.Contains("not enough memory", StringComparison.OrdinalIgnoreCase)
                    || msg.Contains("insufficient memory", StringComparison.OrdinalIgnoreCase)
                    || msg.Contains("cannot display the requested font", StringComparison.OrdinalIgnoreCase)
                    || msg.Contains("NORMAL.DOTM", StringComparison.OrdinalIgnoreCase)
                    || msg.Contains("dialog box is open", StringComparison.OrdinalIgnoreCase)
                    || msg.Contains("Command failed", StringComparison.OrdinalIgnoreCase)
                    || ex.HResult == unchecked((int)0x800A13E9);
            }

            private static bool IsTransientComBusy(COMException ex)
            {
                int hr = ex.HResult;

                return hr == unchecked((int)0x80010001)
                    || hr == unchecked((int)0x8001010A);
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
                string marker = $"RocxWordExporter-{Guid.NewGuid():N}";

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
                        proc.Kill();
                        proc.WaitForExit(2000);
                    }
                }
                catch
                {
                }
            }

            [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
            private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

            [DllImport("user32.dll")]
            private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
        }
    }

    /// <summary>
    /// JSON startup line emitted by persistent server mode.
    /// </summary>
    internal sealed class StartupMessage
    {
        /// <summary>
        /// Initializes a new <see cref="StartupMessage"/> instance.
        /// </summary>
        /// <param name="ready">True when Word COM initialized successfully.</param>
        /// <param name="wordPid">OS PID of the managed WINWORD.EXE process.</param>
        /// <param name="error">Optional startup error message.</param>
        public StartupMessage(bool ready, int? wordPid, string? error)
        {
            Ready = ready;
            WordPid = wordPid;
            Error = error;
        }

        /// <summary>
        /// Gets a value indicating whether the worker is ready for requests.
        /// </summary>
        [JsonPropertyName("ready")]
        public bool Ready { get; }

        /// <summary>
        /// Gets the managed WINWORD.EXE process ID, if known.
        /// </summary>
        [JsonPropertyName("word_pid")]
        public int? WordPid { get; }

        /// <summary>
        /// Gets the optional startup error message.
        /// </summary>
        [JsonPropertyName("error")]
        public string? Error { get; }
    }

    /// <summary>
    /// NDJSON export request read from stdin.
    /// </summary>
    internal sealed class ExportRequest
    {
        /// <summary>
        /// Gets or sets the input document path.
        /// </summary>
        [JsonPropertyName("input")]
        public string? Input { get; set; }

        /// <summary>
        /// Gets or sets the destination PDF path.
        /// </summary>
        [JsonPropertyName("output")]
        public string? Output { get; set; }

        /// <summary>
        /// Gets or sets whether periodic Word instance recycling is allowed before this export.
        /// </summary>
        [JsonPropertyName("allow_recycle")]
        public bool? AllowRecycle { get; set; }
    }

    /// <summary>
    /// NDJSON export response written to stdout.
    /// </summary>
    internal sealed class ExportResponse
    {
        /// <summary>
        /// Initializes a new <see cref="ExportResponse"/> instance.
        /// </summary>
        /// <param name="ok">True when the PDF export succeeded.</param>
        /// <param name="error">Error description when <paramref name="ok"/> is false.</param>
        /// <param name="wordPid">Managed WINWORD.EXE PID.</param>
        public ExportResponse(bool ok, string? error, int? wordPid)
        {
            Ok = ok;
            Error = error;
            WordPid = wordPid;
        }

        /// <summary>
        /// Gets a value indicating whether the export succeeded.
        /// </summary>
        [JsonPropertyName("ok")]
        public bool Ok { get; }

        /// <summary>
        /// Gets the failure description when export failed.
        /// </summary>
        [JsonPropertyName("error")]
        public string? Error { get; }

        /// <summary>
        /// Gets the managed WINWORD.EXE PID.
        /// </summary>
        [JsonPropertyName("word_pid")]
        public int? WordPid { get; }
    }

    [JsonSourceGenerationOptions(WriteIndented = false)]
    [JsonSerializable(typeof(StartupMessage))]
    [JsonSerializable(typeof(ExportRequest))]
    [JsonSerializable(typeof(ExportResponse))]
    internal sealed partial class ExporterJsonContext : JsonSerializerContext
    {
    }
}

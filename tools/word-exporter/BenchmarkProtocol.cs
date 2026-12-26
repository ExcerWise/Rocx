using System;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Rocx.WordExporter
{
    /// <summary>
    /// Normalized outcome codes returned by benchmark mode.
    /// </summary>
    internal static class BenchmarkOutcomes
    {
        public const string Ok                   = "ok";
        public const string Encrypted            = "encrypted";
        public const string UnsupportedOrCorrupt = "unsupported_or_corrupt";
        public const string ModalBlocked         = "modal_blocked";
        public const string ComError             = "com_error";
    }

    /// <summary>
    /// NDJSON request payload supporting both legacy fidelity exports and multi-stage benchmark runs.
    /// </summary>
    internal sealed class BenchmarkRequest
    {
        /// <summary>
        /// Gets or sets the optional server mode (<c>"benchmark"</c> for multi-stage timing; omitted for legacy export).
        /// </summary>
        [JsonPropertyName("mode")]
        public string? Mode { get; set; }

        /// <summary>
        /// Gets or sets the source document path.
        /// </summary>
        [JsonPropertyName("input")]
        public string? Input { get; set; }

        /// <summary>
        /// Gets or sets the destination PDF path for legacy export mode.
        /// </summary>
        [JsonPropertyName("output")]
        public string? Output { get; set; }

        /// <summary>
        /// Gets or sets the destination <c>.docx</c> path for benchmark save stage.
        /// </summary>
        [JsonPropertyName("out_docx")]
        public string? OutDocx { get; set; }

        /// <summary>
        /// Gets or sets the destination <c>.pdf</c> path for benchmark export stage.
        /// </summary>
        [JsonPropertyName("out_pdf")]
        public string? OutPdf { get; set; }

        /// <summary>
        /// Gets or sets whether periodic Word instance recycling is allowed before this document.
        /// </summary>
        [JsonPropertyName("allow_recycle")]
        public bool? AllowRecycle { get; set; }

        /// <summary>
        /// Gets or sets the maximum number of processed documents before proactively recycling Word.
        /// </summary>
        [JsonPropertyName("max_exports_per_instance")]
        public int? MaxExportsPerInstance { get; set; }

        /// <summary>
        /// Gets or sets the modal dialog grace period in milliseconds before terminating Word.
        /// </summary>
        [JsonPropertyName("dialog_grace_ms")]
        public int? DialogGraceMs { get; set; }

        /// <summary>
        /// Gets or sets whether to force pagination via <c>ComputeStatistics(wdStatisticPages)</c> after open.
        /// </summary>
        [JsonPropertyName("measure_paginate")]
        public bool? MeasurePaginate { get; set; }
    }

    /// <summary>
    /// NDJSON response emitted for <c>mode: "benchmark"</c> requests.
    /// </summary>
    internal sealed class BenchmarkResponse
    {
        /// <summary>
        /// Gets or sets a value indicating whether all requested benchmark stages succeeded.
        /// </summary>
        [JsonPropertyName("ok")]
        public bool Ok { get; set; }

        /// <summary>
        /// Gets or sets the normalized outcome code.
        /// </summary>
        [JsonPropertyName("outcome")]
        public string Outcome { get; set; } = BenchmarkOutcomes.ComError;

        /// <summary>
        /// Gets or sets the optional error detail when <see cref="Ok"/> is false.
        /// </summary>
        [JsonPropertyName("error")]
        public string? Error { get; set; }

        /// <summary>
        /// Gets or sets the OS PID of the managed WINWORD.EXE process.
        /// </summary>
        [JsonPropertyName("word_pid")]
        public int? WordPid { get; set; }

        /// <summary>
        /// Gets or sets the detected Microsoft Word version and build string.
        /// </summary>
        [JsonPropertyName("word_version")]
        public string? WordVersion { get; set; }

        /// <summary>
        /// Gets or sets a value indicating whether Word was recycled before handling this document.
        /// </summary>
        [JsonPropertyName("recycled")]
        public bool Recycled { get; set; }

        /// <summary>
        /// Gets or sets the recycle duration in milliseconds when <see cref="Recycled"/> is true.
        /// </summary>
        [JsonPropertyName("recycle_ms")]
        public double? RecycleMs { get; set; }

        /// <summary>
        /// Gets or sets the open stage duration in milliseconds.
        /// </summary>
        [JsonPropertyName("open_ms")]
        public double? OpenMs { get; set; }

        /// <summary>
        /// Gets or sets the optional forced pagination duration in milliseconds.
        /// </summary>
        [JsonPropertyName("paginate_ms")]
        public double? PaginateMs { get; set; }

        /// <summary>
        /// Gets or sets the page count reported by Word when pagination is measured.
        /// </summary>
        [JsonPropertyName("word_page_count")]
        public int? WordPageCount { get; set; }

        /// <summary>
        /// Gets or sets the save-to-DOCX duration in milliseconds.
        /// </summary>
        [JsonPropertyName("save_docx_ms")]
        public double? SaveDocxMs { get; set; }

        /// <summary>
        /// Gets or sets the export-to-PDF duration in milliseconds.
        /// </summary>
        [JsonPropertyName("export_pdf_ms")]
        public double? ExportPdfMs { get; set; }

        /// <summary>
        /// Gets or sets the close stage duration in milliseconds.
        /// </summary>
        [JsonPropertyName("close_ms")]
        public double? CloseMs { get; set; }

        /// <summary>
        /// Gets or sets the WINWORD.EXE working set size in bytes after processing.
        /// </summary>
        [JsonPropertyName("working_set_bytes")]
        public long? WorkingSetBytes { get; set; }

        /// <summary>
        /// Gets or sets the WINWORD.EXE peak working set size in bytes.
        /// </summary>
        [JsonPropertyName("peak_working_set_bytes")]
        public long? PeakWorkingSetBytes { get; set; }

        /// <summary>
        /// Gets or sets the captured modal dialog caption when terminated by the watchdog.
        /// </summary>
        [JsonPropertyName("dialog_title")]
        public string? DialogTitle { get; set; }

        /// <summary>
        /// Creates a failure response with the specified outcome and detail message.
        /// </summary>
        /// <param name="outcome">Normalized outcome code.</param>
        /// <param name="error">Human-readable failure detail.</param>
        /// <param name="wordPid">Managed Word PID, if known.</param>
        /// <param name="wordVersion">Detected Word version string, if known.</param>
        /// <returns>A populated failure <see cref="BenchmarkResponse"/>.</returns>
        public static BenchmarkResponse Failure(
            string outcome,
            string error,
            int? wordPid,
            string? wordVersion)
        {
            return new BenchmarkResponse
            {
                Ok          = false,
                Outcome     = outcome,
                Error       = error,
                WordPid     = wordPid,
                WordVersion = wordVersion,
            };
        }
    }

    /// <summary>
    /// Classifies Microsoft Word COM exceptions and modal dialog captions into benchmark outcomes.
    /// </summary>
    internal static class WordOutcomeClassifier
    {
        private static readonly string[] PasswordMarkers =
        {
            "password",
            "encrypted",
            "protected view",
            "rights management",
            "information rights",
            "credentials",
            "incorrect password",
            "allow the content to be re-used",
            "set permissions",
        };

        private static readonly string[] CorruptMarkers =
        {
            "appears to be corrupted",
            "file is corrupted",
            "cannot be opened because there are problems with the contents",
            "cannot open the file",
            "error opening the file",
            "unable to read file",
            "unable to read this document",
            "it may be corrupt",
            "not a valid",
            "invalid file",
            "format is not supported",
            "file block settings in the trust center",
            "word experienced an error trying to open",
            "we found a problem with some content",
            "sorry, we couldn't find your file",
        };

        /// <summary>
        /// Determines whether an incoming JSON request targets benchmark mode.
        /// </summary>
        /// <param name="request">Parsed request object.</param>
        /// <returns>True when <see cref="BenchmarkRequest.Mode"/> equals <c>"benchmark"</c>.</returns>
        public static bool IsBenchmarkRequest(BenchmarkRequest request)
        {
            return string.Equals(request.Mode, "benchmark", StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>
        /// Classifies a Word COM exception into a normalized benchmark outcome code.
        /// </summary>
        /// <param name="ex">COM exception raised by Word automation.</param>
        /// <returns>One of <see cref="BenchmarkOutcomes"/>.</returns>
        public static string ClassifyComException(COMException ex)
        {
            string message = ex.Message ?? string.Empty;

            return ClassifyError(ex.HResult, message);
        }

        /// <summary>
        /// Classifies an HRESULT and error message into a normalized benchmark outcome code.
        /// </summary>
        /// <param name="hResult">COM HRESULT code.</param>
        /// <param name="message">Exception message text.</param>
        /// <returns>One of <see cref="BenchmarkOutcomes"/>.</returns>
        public static string ClassifyError(int hResult, string message)
        {
            string text = message ?? string.Empty;

            if (ContainsAny(text, PasswordMarkers))
            {
                return BenchmarkOutcomes.Encrypted;
            }

            if (hResult == unchecked((int)0x800A148B)
                || hResult == unchecked((int)0x800A16A0)
                || hResult == unchecked((int)0x800A1401))
            {
                return BenchmarkOutcomes.Encrypted;
            }

            if (ContainsAny(text, CorruptMarkers))
            {
                return BenchmarkOutcomes.UnsupportedOrCorrupt;
            }

            if (hResult == unchecked((int)0x800A16A9)
                || hResult == unchecked((int)0x800A16A7)
                || hResult == unchecked((int)0x800A141F)
                || hResult == unchecked((int)0x800A18A0))
            {
                return BenchmarkOutcomes.UnsupportedOrCorrupt;
            }

            return BenchmarkOutcomes.ComError;
        }

        /// <summary>
        /// Classifies a blocking modal dialog title as <see cref="BenchmarkOutcomes.Encrypted"/>
        /// when it indicates password/DRM protection, or <see cref="BenchmarkOutcomes.ModalBlocked"/> otherwise.
        /// </summary>
        /// <param name="title">Captured modal dialog window title.</param>
        /// <returns>Normalized outcome code.</returns>
        public static string ClassifyDialogCaption(string? title)
        {
            string text = title ?? string.Empty;

            if (ContainsAny(text, PasswordMarkers))
            {
                return BenchmarkOutcomes.Encrypted;
            }

            return BenchmarkOutcomes.ModalBlocked;
        }

        /// <summary>
        /// Deserializes a serve-mode NDJSON line as a <see cref="BenchmarkRequest"/>.
        /// </summary>
        /// <param name="line">Raw JSON line from stdin.</param>
        /// <returns>Parsed <see cref="BenchmarkRequest"/>, or null if JSON is null literal.</returns>
        public static BenchmarkRequest? ParseRequest(string line)
        {
            return JsonSerializer.Deserialize(line, BenchmarkJsonContext.Default.BenchmarkRequest);
        }

        /// <summary>
        /// Serializes a <see cref="BenchmarkResponse"/> into a single NDJSON line.
        /// </summary>
        /// <param name="response">Response object to serialize.</param>
        /// <returns>Compact UTF-8 JSON string without trailing newline.</returns>
        public static string SerializeResponse(BenchmarkResponse response)
        {
            return JsonSerializer.Serialize(response, BenchmarkJsonContext.Default.BenchmarkResponse);
        }

        private static bool ContainsAny(string haystack, string[] needles)
        {
            foreach (string needle in needles)
            {
                if (haystack.Contains(needle, StringComparison.OrdinalIgnoreCase))
                {
                    return true;
                }
            }

            return false;
        }
    }

    [JsonSourceGenerationOptions(WriteIndented = false)]
    [JsonSerializable(typeof(BenchmarkRequest))]
    [JsonSerializable(typeof(BenchmarkResponse))]
    internal sealed partial class BenchmarkJsonContext : JsonSerializerContext
    {
    }
}

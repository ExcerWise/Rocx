using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Validation;

namespace Rocx.OoxmlValidator
{
    /// <summary>
    /// Validates OOXML WordprocessingML (.docx) packages against ECMA-376/Office schemas.
    /// </summary>
    internal static class Program
    {
        private const int MaxReportedErrors = 200;
        private const int MaxSignatureBuckets = 50_000;

        /// <summary>
        /// Entry point supporting one-shot (&lt;docx-path&gt; [--version ...]) and persistent (--serve [--version ...]) modes.
        /// </summary>
        /// <param name="args">Command-line arguments.</param>
        /// <returns>Zero when validation completes; non-zero on invalid arguments or I/O failures.</returns>
        public static int Main(string[] args)
        {
            Console.InputEncoding = new UTF8Encoding(false);
            Console.OutputEncoding = new UTF8Encoding(false);

            string? filePath = null;
            FileFormatVersions version = FileFormatVersions.Office2021;
            bool serve = false;

            if (!TryParseArgs(args, ref filePath, ref version, ref serve, out string? parseError))
            {
                Console.Error.WriteLine(parseError);

                return 2;
            }

            if (serve)
            {
                return RunServer(version);
            }

            if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath))
            {
                Console.Error.WriteLine($"Input file not found: {filePath}");

                return 3;
            }

            try
            {
                ValidationReport report = ValidatePackage(filePath, version);
                string json = JsonSerializer.Serialize(report, ValidatorJsonContext.Default.ValidationReport);
                Console.WriteLine(json);

                return 0;
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine($"Validation failed: {ex.Message}");

                return 4;
            }
        }

        private static int RunServer(FileFormatVersions version)
        {
            string readyJson = JsonSerializer.Serialize(
                new ServeStartupMessage(true),
                ValidatorJsonContext.Default.ServeStartupMessage);
            Console.WriteLine(readyJson);
            Console.Out.Flush();

            string? line;

            while ((line = Console.ReadLine()) != null)
            {
                if (string.IsNullOrWhiteSpace(line))
                {
                    continue;
                }

                HandleServeLine(line, version);
            }

            return 0;
        }

        private static void HandleServeLine(string line, FileFormatVersions version)
        {
            ServeRequest? req;

            try
            {
                req = JsonSerializer.Deserialize(line, ValidatorJsonContext.Default.ServeRequest);
            }
            catch (Exception ex)
            {
                WriteServeResponse(false, null, $"invalid request JSON: {ex.Message}");

                return;
            }

            if (req == null || string.IsNullOrWhiteSpace(req.Path))
            {
                WriteServeResponse(false, null, "request must include non-empty path");

                return;
            }

            if (!File.Exists(req.Path))
            {
                WriteServeResponse(false, null, $"Input file not found: {req.Path}");

                return;
            }

            try
            {
                ValidationReport report = ValidatePackage(req.Path, version);
                WriteServeResponse(true, report, null);
            }
            catch (Exception ex)
            {
                WriteServeResponse(false, null, ex.Message);
            }
        }

        private static void WriteServeResponse(bool ok, ValidationReport? report, string? error)
        {
            ServeResponse resp = new ServeResponse(ok, report, error);
            string json = JsonSerializer.Serialize(resp, ValidatorJsonContext.Default.ServeResponse);
            Console.WriteLine(json);
            Console.Out.Flush();
        }

        private static bool TryParseArgs(
            string[] args,
            ref string? filePath,
            ref FileFormatVersions version,
            ref bool serve,
            out string? error)
        {
            error = null;

            for (int index = 0; index < args.Length; index++)
            {
                string arg = args[index];

                if (arg == "--serve")
                {
                    serve = true;

                    continue;
                }

                if (arg == "--version")
                {
                    if (index + 1 >= args.Length)
                    {
                        error = "Missing value for --version";

                        return false;
                    }

                    string rawVersion = args[++index];

                    if (!TryParseVersion(rawVersion, out version))
                    {
                        error = $"Unsupported --version value: {rawVersion}";

                        return false;
                    }

                    continue;
                }

                if (arg.StartsWith("--", StringComparison.Ordinal))
                {
                    error = $"Unknown flag: {arg}";

                    return false;
                }

                if (filePath != null)
                {
                    error = $"Unexpected extra argument: {arg}";

                    return false;
                }

                filePath = arg;
            }

            if (serve && filePath != null)
            {
                error = "Cannot combine --serve with a file path";

                return false;
            }

            if (!serve && filePath == null)
            {
                error = "Usage: OoxmlValidator <docx-path> [--version Office2021|Microsoft365] | OoxmlValidator --serve [--version ...]";

                return false;
            }

            return true;
        }

        private static bool TryParseVersion(string raw, out FileFormatVersions version)
        {
            if (string.Equals(raw, "Office2021", StringComparison.OrdinalIgnoreCase))
            {
                version = FileFormatVersions.Office2021;

                return true;
            }

            if (string.Equals(raw, "Microsoft365", StringComparison.OrdinalIgnoreCase))
            {
                version = FileFormatVersions.Microsoft365;

                return true;
            }

            if (string.Equals(raw, "Office2019", StringComparison.OrdinalIgnoreCase))
            {
                version = FileFormatVersions.Office2019;

                return true;
            }

            version = FileFormatVersions.Office2021;

            return false;
        }

        private static ValidationReport ValidatePackage(string filePath, FileFormatVersions version)
        {
            using WordprocessingDocument document = WordprocessingDocument.Open(filePath, false);
            OpenXmlValidator validator = new OpenXmlValidator(version)
            {
                MaxNumberOfErrors = 0,
            };
            List<ValidationErrorEntry> entries = new List<ValidationErrorEntry>();
            Dictionary<(string Id, string Part, string Path), SignatureAccumulator> buckets =
                new Dictionary<(string Id, string Part, string Path), SignatureAccumulator>();
            int totalErrors = 0;
            bool truncated = false;

            foreach (ValidationErrorInfo error in validator.Validate(document))
            {
                totalErrors++;

                string id = error.Id ?? string.Empty;
                string partUri = error.Part?.Uri?.ToString() ?? string.Empty;
                string xpath = error.Path?.XPath ?? string.Empty;
                string description = error.Description ?? string.Empty;

                if (entries.Count < MaxReportedErrors)
                {
                    entries.Add(new ValidationErrorEntry(id, partUri, xpath, description));
                }

                RecordSignatureBucket(buckets, (id, partUri, xpath), description, ref truncated);
            }

            List<ValidationSignatureCount> signatures = BuildSignatureList(buckets);

            return new ValidationReport(totalErrors == 0, totalErrors, entries, truncated, signatures);
        }

        /// <summary>
        /// Increments or registers a unique validation signature bucket up to <see cref="MaxSignatureBuckets"/>.
        /// </summary>
        /// <param name="buckets">Map from signature key to accumulator.</param>
        /// <param name="key">Tuple of validator rule ID, part URI, and XPath.</param>
        /// <param name="description">Representative diagnostic message for the signature.</param>
        /// <param name="truncated">Set to true if distinct signatures exceed <see cref="MaxSignatureBuckets"/>.</param>
        private static void RecordSignatureBucket(
            Dictionary<(string Id, string Part, string Path), SignatureAccumulator> buckets,
            (string Id, string Part, string Path) key,
            string description,
            ref bool truncated)
        {
            if (buckets.TryGetValue(key, out SignatureAccumulator? existing))
            {
                existing.Count++;

                return;
            }

            if (buckets.Count >= MaxSignatureBuckets)
            {
                truncated = true;

                return;
            }

            buckets.Add(key, new SignatureAccumulator(description));
        }

        /// <summary>
        /// Materializes accumulated signature counts into a serializable report list.
        /// </summary>
        /// <param name="buckets">Map of signature buckets collected during validation.</param>
        /// <returns>List of signature count entries.</returns>
        private static List<ValidationSignatureCount> BuildSignatureList(
            Dictionary<(string Id, string Part, string Path), SignatureAccumulator> buckets)
        {
            List<ValidationSignatureCount> signatures = new List<ValidationSignatureCount>(buckets.Count);

            foreach (KeyValuePair<(string Id, string Part, string Path), SignatureAccumulator> pair in buckets)
            {
                signatures.Add(new ValidationSignatureCount(
                    pair.Key.Id,
                    pair.Key.Part,
                    pair.Key.Path,
                    pair.Value.Count,
                    pair.Value.SampleDescription));
            }

            return signatures;
        }

        /// <summary>
        /// Mutable accumulator for per-signature validation error counts.
        /// </summary>
        private sealed class SignatureAccumulator
        {
            /// <summary>
            /// Initializes a new <see cref="SignatureAccumulator"/> with count 1.
            /// </summary>
            /// <param name="sampleDescription">First observed diagnostic description.</param>
            public SignatureAccumulator(string sampleDescription)
            {
                Count             = 1;
                SampleDescription = sampleDescription;
            }

            /// <summary>
            /// Gets or sets the number of matching validation errors.
            /// </summary>
            public int Count { get; set; }

            /// <summary>
            /// Gets the representative diagnostic description.
            /// </summary>
            public string SampleDescription { get; }
        }
    }

    /// <summary>
    /// JSON-serializable OOXML schema validation result.
    /// </summary>
    internal sealed class ValidationReport
    {
        /// <summary>
        /// Initializes a new <see cref="ValidationReport"/> instance.
        /// </summary>
        /// <param name="valid">True when zero schema errors were found.</param>
        /// <param name="errorCount">Total number of schema validation errors.</param>
        /// <param name="errors">Bounded list of schema error details.</param>
        /// <param name="truncated">True when unique signature buckets reached the safety cap.</param>
        /// <param name="signatureCounts">Grouped signature counts for exact multiset diffing.</param>
        public ValidationReport(
            bool valid,
            int errorCount,
            List<ValidationErrorEntry> errors,
            bool truncated,
            List<ValidationSignatureCount> signatureCounts)
        {
            Valid           = valid;
            ErrorCount      = errorCount;
            Errors          = errors;
            Truncated       = truncated;
            SignatureCounts = signatureCounts;
        }

        /// <summary>
        /// Gets a value indicating whether the package passed schema validation.
        /// </summary>
        [JsonPropertyName("valid")]
        public bool Valid { get; }

        /// <summary>
        /// Gets the total number of schema errors observed.
        /// </summary>
        [JsonPropertyName("error_count")]
        public int ErrorCount { get; }

        /// <summary>
        /// Gets the bounded sample of schema error entries.
        /// </summary>
        [JsonPropertyName("errors")]
        public List<ValidationErrorEntry> Errors { get; }

        /// <summary>
        /// Gets a value indicating whether unique signature buckets were truncated.
        /// </summary>
        [JsonPropertyName("truncated")]
        public bool Truncated { get; }

        /// <summary>
        /// Gets the grouped signature counts for multiset diffing.
        /// </summary>
        [JsonPropertyName("signature_counts")]
        public List<ValidationSignatureCount> SignatureCounts { get; }
    }

    /// <summary>
    /// Aggregated schema violation signature count for one `(id, part, path)` tuple.
    /// </summary>
    internal sealed class ValidationSignatureCount
    {
        /// <summary>
        /// Initializes a new <see cref="ValidationSignatureCount"/> instance.
        /// </summary>
        /// <param name="id">Validator rule identifier.</param>
        /// <param name="part">OPC part URI containing the violation.</param>
        /// <param name="path">XPath to the violating element or attribute.</param>
        /// <param name="count">Number of occurrences observed.</param>
        /// <param name="sampleDescription">Representative diagnostic message.</param>
        public ValidationSignatureCount(
            string id,
            string part,
            string path,
            int count,
            string sampleDescription)
        {
            Id                = id;
            Part              = part;
            Path              = path;
            Count             = count;
            SampleDescription = sampleDescription;
        }

        /// <summary>
        /// Gets the validator rule identifier.
        /// </summary>
        [JsonPropertyName("id")]
        public string Id { get; }

        /// <summary>
        /// Gets the OPC part URI containing the violation.
        /// </summary>
        [JsonPropertyName("part")]
        public string Part { get; }

        /// <summary>
        /// Gets the XPath to the violating node.
        /// </summary>
        [JsonPropertyName("path")]
        public string Path { get; }

        /// <summary>
        /// Gets the occurrence count for this signature.
        /// </summary>
        [JsonPropertyName("count")]
        public int Count { get; }

        /// <summary>
        /// Gets a representative diagnostic description.
        /// </summary>
        [JsonPropertyName("sample_description")]
        public string SampleDescription { get; }
    }

    /// <summary>
    /// Single OOXML schema validation diagnostic entry.
    /// </summary>
    internal sealed class ValidationErrorEntry
    {
        /// <summary>
        /// Initializes a new <see cref="ValidationErrorEntry"/> instance.
        /// </summary>
        /// <param name="id">Validator rule identifier.</param>
        /// <param name="part">OPC part URI containing the violation.</param>
        /// <param name="path">XPath to the violating element or attribute.</param>
        /// <param name="description">Human-readable validation diagnostic.</param>
        public ValidationErrorEntry(string id, string part, string path, string description)
        {
            Id = id;
            Part = part;
            Path = path;
            Description = description;
        }

        /// <summary>
        /// Gets the validator rule identifier.
        /// </summary>
        [JsonPropertyName("id")]
        public string Id { get; }

        /// <summary>
        /// Gets the OPC part URI containing the violation.
        /// </summary>
        [JsonPropertyName("part")]
        public string Part { get; }

        /// <summary>
        /// Gets the XPath to the violating node.
        /// </summary>
        [JsonPropertyName("path")]
        public string Path { get; }

        /// <summary>
        /// Gets the diagnostic message.
        /// </summary>
        [JsonPropertyName("description")]
        public string Description { get; }
    }

    /// <summary>
    /// JSON startup line emitted by persistent validator server mode.
    /// </summary>
    internal sealed class ServeStartupMessage
    {
        /// <summary>
        /// Initializes a new <see cref="ServeStartupMessage"/> instance.
        /// </summary>
        /// <param name="ready">True when the validator server is ready.</param>
        public ServeStartupMessage(bool ready)
        {
            Ready = ready;
        }

        /// <summary>
        /// Gets a value indicating whether the validator server is ready.
        /// </summary>
        [JsonPropertyName("ready")]
        public bool Ready { get; }
    }

    /// <summary>
    /// NDJSON validation request read from stdin in --serve mode.
    /// </summary>
    internal sealed class ServeRequest
    {
        /// <summary>
        /// Gets or sets the input OOXML package path.
        /// </summary>
        [JsonPropertyName("path")]
        public string? Path { get; set; }
    }

    /// <summary>
    /// NDJSON validation response written to stdout in --serve mode.
    /// </summary>
    internal sealed class ServeResponse
    {
        /// <summary>
        /// Initializes a new <see cref="ServeResponse"/> instance.
        /// </summary>
        /// <param name="ok">True when validation succeeded.</param>
        /// <param name="report">Validation report when <paramref name="ok"/> is true.</param>
        /// <param name="error">Error message when <paramref name="ok"/> is false.</param>
        public ServeResponse(bool ok, ValidationReport? report, string? error)
        {
            Ok = ok;
            Report = report;
            Error = error;
        }

        /// <summary>
        /// Gets a value indicating whether validation succeeded.
        /// </summary>
        [JsonPropertyName("ok")]
        public bool Ok { get; }

        /// <summary>
        /// Gets the validation report when successful.
        /// </summary>
        [JsonPropertyName("report")]
        public ValidationReport? Report { get; }

        /// <summary>
        /// Gets the error description when validation failed.
        /// </summary>
        [JsonPropertyName("error")]
        public string? Error { get; }
    }

    [JsonSourceGenerationOptions(WriteIndented = false)]
    [JsonSerializable(typeof(ValidationReport))]
    [JsonSerializable(typeof(ServeStartupMessage))]
    [JsonSerializable(typeof(ServeRequest))]
    [JsonSerializable(typeof(ServeResponse))]
    internal sealed partial class ValidatorJsonContext : JsonSerializerContext
    {
    }
}

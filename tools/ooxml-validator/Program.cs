using System;
using System.Collections.Generic;
using System.IO;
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

        /// <summary>
        /// Entry point for the OOXML validator CLI utility.
        /// </summary>
        /// <param name="args">Command-line arguments: &lt;docx-path&gt; [--version Office2021|Microsoft365].</param>
        /// <returns>Zero when validation completes; non-zero on invalid arguments or I/O failures.</returns>
        public static int Main(string[] args)
        {
            string? filePath = null;
            FileFormatVersions version = FileFormatVersions.Office2021;

            if (!TryParseArgs(args, ref filePath, ref version, out string? parseError))
            {
                Console.Error.WriteLine(parseError);

                return 2;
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

        private static bool TryParseArgs(
            string[] args,
            ref string? filePath,
            ref FileFormatVersions version,
            out string? error)
        {
            error = null;

            for (int index = 0; index < args.Length; index++)
            {
                string arg = args[index];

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

            if (filePath == null)
            {
                error = "Usage: OoxmlValidator <docx-path> [--version Office2021|Microsoft365]";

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
            OpenXmlValidator validator = new OpenXmlValidator(version);
            List<ValidationErrorEntry> entries = new List<ValidationErrorEntry>();
            int totalErrors = 0;

            foreach (ValidationErrorInfo error in validator.Validate(document))
            {
                totalErrors++;

                if (entries.Count < MaxReportedErrors)
                {
                    string partUri = error.Part?.Uri?.ToString() ?? string.Empty;
                    string xpath = error.Path?.XPath ?? string.Empty;
                    string description = error.Description ?? string.Empty;

                    entries.Add(new ValidationErrorEntry(
                        error.Id ?? string.Empty,
                        partUri,
                        xpath,
                        description));
                }
            }

            return new ValidationReport(totalErrors == 0, totalErrors, entries);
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
        public ValidationReport(bool valid, int errorCount, List<ValidationErrorEntry> errors)
        {
            Valid = valid;
            ErrorCount = errorCount;
            Errors = errors;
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

    [JsonSourceGenerationOptions(WriteIndented = false)]
    [JsonSerializable(typeof(ValidationReport))]
    internal sealed partial class ValidatorJsonContext : JsonSerializerContext
    {
    }
}

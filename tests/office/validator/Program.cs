// Validates DOCX and PPTX files against the OOXML schemas with the Open XML
// SDK's OpenXmlValidator, for the newest file format version it knows
// (Microsoft 365), which accepts the extensions of Office 2010 to 2016 that
// Folio writes (a14:m, asvg:svgBlip) inside their markup-compatibility
// wrappers.
//
// Usage: dotnet run --project tests/office/validator -- <file>...
//
// Writes one line per error: the file, a tab, then the part, the error's
// id, its XPath and its description. Exits with 0 when every file is
// valid, 1 when any is not and 2 on a bad command line.

using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Validation;

if (args.Length == 0)
{
    Console.Error.WriteLine("usage: validator <file.docx|file.pptx>...");
    return 2;
}

var validator = new OpenXmlValidator(FileFormatVersions.Microsoft365);
var invalid = false;
foreach (var path in args)
{
    foreach (var error in Validate(validator, path))
    {
        invalid = true;
        Console.WriteLine($"{path}\t{Line(error)}");
    }
}
return invalid ? 1 : 0;

static IEnumerable<string> Validate(OpenXmlValidator validator, string path)
{
    OpenXmlPackage package;
    try
    {
        package = Path.GetExtension(path).ToLowerInvariant() switch
        {
            ".docx" => WordprocessingDocument.Open(path, false),
            ".pptx" => PresentationDocument.Open(path, false),
            var ext => throw new ArgumentException($"not a DOCX or PPTX file ({ext})"),
        };
    }
    catch (Exception e) when (e is OpenXmlPackageException or InvalidDataException
                                  or IOException or ArgumentException)
    {
        return [$"the package does not open: {e.Message}"];
    }
    using (package)
    {
        return validator.Validate(package)
            .Select(e => $"{e.Part?.Uri} {e.Id} {e.Path?.XPath}: {e.Description}")
            .ToList();
    }
}

static string Line(string error) => error.ReplaceLineEndings(" ");

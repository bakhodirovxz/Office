# Importing OpenDocument spreadsheets

Open an `.ods` file with File → Open, drag it onto GridCraft, or pass it to the CLI. GridCraft
opens it as a new workbook and shows what could not be imported.

The import reads values, live formulas, names, cell formats, column widths, row heights, page setup,
conditional formats, filters, frozen panes, merged cells, charts and PNG/JPEG pictures.

Not imported: comments, links, shapes, data validation, colour scales and metafile pictures. A
formula with no counterpart keeps its **last saved result** as a value, and a warning says so.
GridCraft does not write ODS files.

Save opens Save As and suggests a new `.xlsx` file. The source ODS file is not used as the
workbook's save destination; requests to save to `.ods` return an error.

```sh
gridcraft-cli info source.ods
gridcraft-cli convert source.ods imported.xlsx
```

CLI import warnings go to stderr, leaving structured output on stdout available for scripts.

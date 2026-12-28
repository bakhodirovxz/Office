# Importing Excel binary workbooks

Open an `.xlsb` file with File → Open, drag it onto GridCraft, or pass it to the CLI.
GridCraft opens it as a new workbook and shows what could not be imported.

The import rewrites the binary parts in memory as the parts of an `.xlsx` file and reads those, so
it keeps what an `.xlsx` file keeps: values, live formulas (array, shared and structured references
included), names, cell formats, column widths, row heights, frozen panes, conditional formats, data
validation, filters, tables, links, comments, protection, page setup, charts and pictures.

Not imported:

- macros, PivotTables (their cells stay as values), chart sheets and links to other workbooks;
- features newer than Excel 2007 that sit in extension blocks, such as sparklines and the solid
  fill of data bars.

A formula that uses one of these keeps its **last saved result** as a value, and a warning says so.
GridCraft does not write XLSB files.

Save opens Save As and suggests a new `.xlsx` file. The source XLSB file is not used as the
workbook's save destination; requests to save to `.xlsb` return an error.

```sh
gridcraft-cli info source.xlsb
gridcraft-cli convert source.xlsb imported.xlsx
```

CLI import warnings go to stderr, leaving structured output on stdout available for scripts.

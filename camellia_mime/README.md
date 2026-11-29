# camellia_mime

A file's type, for file associations: which apps can open it and how the
Files app shows it. Fuchsia has no `shared-mime-info`, so this is a table,
not a database.

## How a type is decided

1. **The name**, when its extension is known.
2. Otherwise **the first 8 KB**: magic bytes; else text if it is valid UTF-8
   with no NUL; else `application/octet-stream`.
3. An empty file is `application/x-zerosize`.

## API

- `detect(path)`: the type of a file (name, then content).
- `by_name(name)`, `by_content(bytes)`: each rule alone.
- `parents(mime)`: the types a type also counts as (e.g. a source file is
  also `text/plain`), so an app declaring the parent opens it.

## Used by

The Files app (`camellia_files`), for Open With, its icons and its
"open with the default app".

## Tests

`fx test camellia_mime_tests`. On the device: the golden scenarios
`files_open_default`, `files_open_sniffed` and `files_set_default`.

## Design

[documentation/s4_file_associations.md](../documentation/s4_file_associations.md)
§4.2.

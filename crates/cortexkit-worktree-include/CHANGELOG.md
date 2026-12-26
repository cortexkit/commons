# Changelog

## 0.1.1

- A pattern with an escaped name, such as `\!cache/item.txt`, now reaches into
  a folder that Git ignores as a whole. The file it names was skipped silently.
- A pattern that ends in a wildcard, such as `/cache/*.txt`, no longer walks
  through the other folders in `cache`. A large one could use up `max_entries`,
  and the selection failed. As a consequence, a pattern without a folder, such as
  `*.log`, doesn't find files there any more: name the folder, or use
  `/cache/**/*.log`.

## 0.1.0

- Select Git-ignored paths using `.worktreeinclude`, with bounded Git discovery
  and traversal of explicitly named ignored folders,
  symlink and reparse-point exclusion, optional credential and size filters,
  and portable selection vectors.
- Open the list without following links. Isolate Git discovery from inherited
  repository paths and disable filesystem-monitor hooks and lazy fetching.

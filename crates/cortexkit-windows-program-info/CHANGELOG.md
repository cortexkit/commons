# Changelog

## 0.1.2

- The icon is CortexKit's new one: the coloured brain on night blue, drawn for each size.

## 0.1.1

- The program also gets a manifest inside, the one Microsoft's linker writes on its own
  (`asInvoker`). A linker's `/MANIFEST:EMBED` has no effect beside this library, because
  a program has one directory of resources, and Windows then took a
  `<program>.exe.manifest` file that somebody put beside the program. Take
  `/MANIFEST:EMBED` out where you pass it.
- `check_program` also says when Windows finds no manifest inside. `has_manifest` gives
  the single answer.

## 0.1.0

- First version. A build script calls `embed`, and Windows then shows the program's
  name, version and icon instead of its file name: in Task Manager, in the list of
  programs that start at login, and in firewall questions. It needs neither `rc.exe`
  nor `windres`, and does nothing for other systems.
- `module_name` gives the plain name of a CortexKit module.
- `check_program`, on Windows, says what is wrong with a finished program's name,
  version or icon. `version_text` and `icon_count` give the single values.
- `object` and the example of the same name write the object file for programs that
  cargo doesn't build, such as Go programs.

# Release text for modules

This step writes the title and the text of a module's GitHub release, so that
every module's release says the same things in the same words:

> **AI Model Routing (Striatum) 0.1.0**
>
> AI Model Routing decides which AI model and which of your accounts serve each model call that CortexKit makes.
>
> CortexKit installs this for you: run `ck setup`, or `ck upgrade` if you already have it. You don't need to download the files below.
>
> This is an alpha version. It needs CortexKit 0.25.12 or newer.
>
> [What it does and how to set it up](https://docs.cortexkit.io/striatum/)

The plain name and the first sentence come from the module's docs page, and the
CortexKit version from `requires_core` in `release-manifest.json`. A missing
sentence or version stops the release, and so does a docs address that doesn't
answer 200 when a tag is built. A rehearsal without a tag doesn't open the
address, because the page may not be public yet.

## Use it

Run the step after `release-manifest.json` is written:

```yaml
- name: Write the release's title and text
  id: release-text
  uses: cortexkit/commons/.github/actions/release-text@<commit>
  with:
    module-id: striatum
    version: ${{ needs.verify.outputs.version }}
    page: docs/module/striatum.md
    manifest: release-assets/release-manifest.json
    first-version: 0.1.0
    changes: .cortexkit/release-notes/v${{ needs.verify.outputs.version }}.md
```

In the same job, publish with:

```yaml
env:
  TITLE: ${{ steps.release-text.outputs.title }}
  TEXT_FILE: ${{ steps.release-text.outputs.text-file }}
run: gh release create "$GITHUB_REF_NAME" --verify-tag --draft --title "$TITLE" --notes-file "$TEXT_FILE"
```

If another job publishes, upload the folder `release-text` as an artifact. It
holds `title.txt` and `text.md`.

## The list of changes

A module's first version has nothing to compare with, so its text ends with the
docs link. Every later version adds "What's new" with the contents of `changes`:
a few Markdown lines for people who use the module, not a list of commits. A
first-level heading at the top of that file is left out, because the text has
its own.

Set `first-version` once and leave it there. Without the file, any other version
stops the release.

## Inputs

| Input | Meaning |
|---|---|
| `module-id` | Module id, such as `striatum`; the docs address is made from it |
| `module-name` | Name in the title; default: the id with a capital letter |
| `version` | Version without the `v` |
| `page` | The module's docs page. It starts with its name as a first-level heading, then a sentence that says what the module does |
| `manifest` | `release-manifest.json` with `requires_core` |
| `first-version` | The module's first public version |
| `changes` | Markdown file with the changes of this version |
| `docs` | Address of the docs page, if it isn't `https://docs.cortexkit.io/<module-id>/` |
| `check-docs` | `true` or `false`; default: `true` when a tag is built |
| `output` | Folder for the two files; default: `release-text` |

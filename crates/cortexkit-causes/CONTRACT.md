# Causes: what went wrong, as facts

An app, a phone or a command line tells a person what went wrong in the person's language. A program
can't send that sentence, because it doesn't know the language. So it sends the facts: which cause,
and the values that a sentence needs. A library that all readers share turns them into words.

This contract defines the entry that carries one cause, where it stands, and the list of causes that
each program publishes. Rules marked **[pinned]** are held by tests or samples.

Two kinds of text don't change: `message` in an error and the log stay in English, for whoever repairs
something and for a language model that reads the answer. No reader shows `message` to a person as the
explanation. It may offer it, together with the code, as "details to copy".

## The entry

```
Cause = {
  code:     string,        // the exact cause, for example "two_keys_stored"
  group:    string,        // what kind of trouble; see "Groups"
  module?:  string,        // whose code this is; absent = the program that answers
  values?:  {name: value}, // what the sentence needs; see "Values"
  started?: string         // "no" | "unknown" | "yes"; see "Trying again"
}
```

**[pinned]** `code` is 1 to 64 characters of `a-z`, `0-9` and `_`, the first a letter. Its meaning never changes. A finer
cause gets a new code, and the old one stays for what is left. A code says one thing that a person can
tell apart from others or can solve; two causes with different remedies never share one.

**[pinned]** `module` is the id of the module, or the name of the program or library, whose list has
the code (1 to 64 characters of `a-z`, `0-9` and `-`). Code and module together are the key. A
program that passes on somebody else's cause keeps that entry as it came and fills in `module` if it
was absent.

**[pinned]** Readers ignore members that they don't know. An entry without a valid `code` or `group`
is skipped, and the rest of the list counts.

## Where causes stand

**[pinned]** Always as a list named `causes`, 1 to 8 entries, the most important first. An empty list
is never sent.

| Place | Member |
|---|---|
| An error answer (`{code, message, detail}`) | `detail.causes` |
| An answer or an event with a state of its own, such as a row that failed | `causes` beside that state |
| A module's health | `causes` in the health report, beside `summary` |
| A text that is stored for a person, such as a notice or an entry of a history | `causes` beside the text |
| A finding of `ck doctor` | `causes` beside `summary`, for a caller that asks for them; see the `cortexkit-doctor` contract |

**[pinned]** The outer `code` of an error stays what readers decide by. Adding causes never changes it
and never splits it. `detail.causes` is not `detail.cause`, which some contracts use as a plain word.

**[pinned]** A passed-on error has the entry of the program that answers first, then those of the
origin. When the way to another computer or module was the trouble, the first entry belongs to
whoever owns that way, because the target was never asked.

**[pinned]** Several things can be wrong at once. Then the list has an entry for each, and a reader
shows at least the first. A reader never joins sentences of different entries into one.

## Groups

The group lets a reader say something true about a code that it doesn't know, because the program is
newer than the reader. It isn't a severity, and buttons don't depend on it alone.

| `group` | The general sentence is about | Example |
|---|---|---|
| `sign_in` | a sign-in or a key that is missing, ended or was refused | a plan's sign-in ended |
| `vault_locked` | saved keys that can't be read before the person unlocks them | after a restart |
| `permission` | something the person hasn't allowed, or took back | a website that isn't allowed |
| `settings` | a setting that is wrong, unknown or waits for an approval | an unknown value in a file |
| `limit` | an amount that is used up: quota, spending, size, number | a plan's five hours are over |
| `connection` | no way to another computer, module or service | offline; a computer is asleep |
| `provider` | an outside service that failed or refused | the provider is overloaded |
| `wait` | something that ends by itself soon | a part is starting |
| `update` | a part that is too old, or an update that didn't finish | a newer version is needed |
| `disk` | storage that is full or can't be read or written | the disk is full |
| `input` | what was typed or chosen can't be used | a name that is taken |
| `not_found` | something that is gone or never was there | a chat that was deleted |
| `defect` | a fault of ours that the person can't solve | a check that failed inside |
| `other` | none of these | |

**[pinned]** A reader treats a group that it doesn't know as `other`. New groups are added rarely, and
a program sends one only when its nearest old group would mislead.

## Values

**[pinned]** A value never holds a sentence, a secret, or anything that only a repairer needs. A path,
an address or a mail address is there only when the person has to act on exactly that one. At most 16
values; names are 1 to 32 characters of `a-z`, `0-9` and `_`, the first a letter.

| Type | JSON | What the reader does with it |
|---|---|---|
| `thing` | `{id: string, name?: string}` | something that the reader may know better: its own name for the id, else `name`; see below |
| `name` | string | a proper name that has no id, shown as it is and never translated: a file, a setting |
| `names` | `{names: [string], total: integer}` | a list of names, at most 20, with "and 3 more" from `total` |
| `quote` | `{text: string, from?: string}` | words from outside, shown as a quote with who said them |
| `choice` | string | one word of a fixed set that the list names; each is translated |
| `count` | integer | a number; also picks the plural form |
| `size` | integer | bytes |
| `money` | `{nanos: integer, currency: string}` | billionths of the currency's unit |
| `time` | integer | a moment, Unix time in milliseconds |
| `duration` | integer | milliseconds |

**[pinned]** A `thing` says in the program's list what it is, `"of"`: `fonso`, `computer`, `project`,
`provider`, `program`, `module` or `model`. A reader often has its own name, picture and page for it,
and on a phone the person's own name for a computer wins. If the reader doesn't know the id and there
is no `name`, it shows the id of a provider, a program, a module or a model. For a Fonso, a computer or
a project it says a neutral word instead, never the id. A program doesn't look up a name only to send
it. A reader shows a kind that it doesn't know like a `name`.

**[pinned]** Strings in values are 1 to 400 characters without control characters. A reader shows
`thing`, `name`, `names` and `quote` apart from the sentence's own words, so that nothing from outside can read
as a part of the sentence. Integers are 0 to 2^53 - 1.

**[pinned]** The types stand in the program's list, not on the wire. A reader that finds a value of
another form than its list says treats the entry as an unknown code.

## Trying again

**[pinned]** `started` stands on causes of work that costs money or changes something. `no` means that
it is proved that nothing began, on any computer. `unknown` means that it may have begun. `yes`
means that it began, and says nothing about how far it came. Absent means that nobody knows more than
the code says.

**[pinned]** A reader offers "Try again" as a harmless button only with `started: "no"`, or where the
code's own words say that repeating changes nothing. With `unknown` it says that the work may have
happened, or may have cost something. A failure is no proof that nothing changed.

## The list of a program

**[pinned]** Each program that sends causes prints its list with `--causes` and exits 0, without a
connection, a store or a settings file. Its release package carries the same bytes as
`causes-<owner>.json`. A library without a program publishes the file.

```
{
  "schema": "cortexkit.causes/v1",
  "owner": "insula",                       // the value of `module`
  "causes": [
    {
      "code": "two_keys_stored",
      "group": "sign_in",
      "about": "Two keys are saved for one provider, and only one can be read. Remove one of them.",
      "values": [
        {"name": "provider", "type": "thing", "of": "provider"},
        {"name": "count", "type": "count", "optional": true}
      ]
    }
  ]
}
```

**[pinned]** Entries are sorted by code, and each code stands once. `about` is one English line for
whoever writes and translates the words: when it happens, and what the person can do about it, if
anything. A `choice` value names its words: `"options": ["expired", "revoked"]`. A
value is there whenever the cause is sent, unless it is `optional`. A sentence has to be right without
an optional value.

**[pinned]** Between two releases a program may add codes and optional values. It never removes a code
that a released version sends, never changes its group's meaning, and never changes or removes a
value. A code that isn't sent any more stays in the list with `"retired": true`.

**[pinned]** Before a release, the shared words must know every code of the list that isn't retired.
On a person's computer the two can still differ, and then the group's general sentence stands.

## What isn't here

- **Approval cards.** What a card says decides what a person allows. An app says it from checked facts
  that it knows. It never shows a general sentence, an unknown code or a group beside "Allow".
- **Words.** The sentences and their translations live with the shared library.
- **What to do about it.** Buttons such as "Sign in again" belong to the words, keyed by module and
  code, so that each app opens its own page.

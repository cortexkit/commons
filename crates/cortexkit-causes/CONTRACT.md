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

**[pinned]** Health with the status `ok` may have an entry that is only information, such as "Standing by:
Birch watches GitHub". It says nothing is wrong, so a reader shows it without a warning. An entry whose
code the reader doesn't know isn't shown there at all, nor is the general sentence of its group: the group
would speak of a trouble that doesn't exist. It shows `summary` or nothing instead (since 0.1.2).

**[pinned]** A passed-on error has the entry of the program that answers first, then those of the
origin. When the way to another computer or module was the trouble, the first entry belongs to
whoever owns that way, because the target was never asked.

**[pinned]** Some error details are read strictly: a published reader drops the whole detail when it
finds a member that it doesn't know. Into such a detail a program puts `causes` only on a route whose
opener names `causes/v1` in the `consumer_capabilities` of `route.open`. A caller names it when each of
its readers of such details skips unknown members. The contract that defines the detail says that it's
one of these, and the rule goes with the detail wherever it stands, also inside a successful answer. Every
other detail gets its causes without being asked.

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
| `choices` | `{choices: [string], total: integer}` | several words of a fixed set that the list names, 1 to 20, each once and translated, with "and 3 more" from `total` (since 0.1.2) |
| `count` | integer | a number; also picks the plural form |
| `size` | integer | bytes |
| `money` | `{nanos: integer, currency: string}` | billionths of the currency's unit |
| `time` | integer | a moment, Unix time in milliseconds |
| `duration` | integer | milliseconds |

**[pinned]** A `thing` says in the program's list what it is, `"of"`: `fonso`, `computer`, `project`,
`provider`, `program`, `module`, `model` or `plugin` (its id is the package's name; since 0.1.2). A reader often has its own name, picture and page for it,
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

**[pinned]** In a list, each entry's `started` speaks only of what its own sender knows. A program that can't
tell, because it answered no and doesn't oversee the rest, leaves it out; it never sends `unknown` for that. The
first entry comes from whoever holds the whole work, so a reader takes "Try again", or the doubt, from the
first entry alone (since 0.1.2).

## The list of a program

**[pinned]** Each program that sends causes prints its list with `--causes` and exits 0, without a
connection, a store or a settings file. Its release has the same bytes as a file of its own,
`causes-<owner>.json`, with its `.sha256`, beside the archives and never inside one. A folder that is
handed over for a trial has it, too. A library without a program has the file in its package.

**[pinned]** A cause that many programs share belongs to the library that finds it, and its words then
stand once. `cortexkit-store` owns what can be wrong with a database, `cortexkit-doctor` what the
check of a store says. A program sends such an entry as the library gives it, with the library's name
as `module`, and doesn't list the code itself. Where the consequence matters more to the person than
the reason ("Nothing can be approved"), the program puts an entry of its own first.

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
anything. A `choice` value names its words: `"options": ["expired", "revoked"]`, and a `choices` value
does the same. A reader that finds a word it doesn't know in `choices` leaves it out and counts it as one
of the "more". A value is there whenever the cause is sent, unless it is `optional`. A sentence has to be right without
an optional value.

**[pinned]** Between two releases a program may add codes and optional values. It never removes a code
that a released version sends, never changes its group's meaning, and never changes or removes a
value. A code that isn't sent any more stays in the list with `"retired": true`.

**[pinned]** An **app** is released only when the shared words that it carries know every code, in every
list published by then, that isn't retired. A module isn't held back by missing words: it hands in the
English for its codes before it publishes its list, and doesn't wait for the translations. On a person's
computer the two can still differ, and then the group's general sentence stands.

## Phrases: our other texts, as facts

Not every text of a program says that something went wrong. An approval card, a notice, the name of a
permission or a line above a tool call are texts, too, and need the person's language (since 0.1.3).

```
Text =
    { code: string, values?: {name: value}, module?: string }   // a phrase of ours
  | "as_written"                                                // not ours; never inside `of`
  | { join: string, of: [Text, …] }                             // several in a row
  | { written: string }                                         // only inside `of`
```

- **A phrase** has the same `code`, `values` and `module` as a cause, by the same rules, and no `group` and no
  `started`.
- **`"as_written"`** stands for a text that isn't ours: a command, a path, a name, an email. A reader shows the
  English member's text as it stands, apart from our own words.
- **`join`** is `sentences`, `paragraphs`, `dots` (" · "), `commas`, `semicolons` or `lines`. `of` has 1 to 32 texts, and a
  `join` inside a `join` is the deepest that's allowed. How a language puts sentences together is the reader's business.
- **`written`** is one part of a row that isn't ours, such as a line that a script printed. The rules for strings in values hold for it.

**[pinned]** The English text stays where it is, complete and required, and both are made from the same data. The texts stand beside it in a
member `words`, under the names of the members that they say. The contract of the thing defines which members that are. A program's own test
proves for each of its samples that the English made from `words` is exactly the text.

**[pinned]** **All or English.** `words` has a text for every member that is shown to a person, or it isn't there. A reader shows all texts of
one thing (a card, a notice, a row) in the person's language, or all of them in English. It shows English if it doesn't know one code,
if one value has another form than its list says, if a `choices` value has a word that it doesn't know, if it doesn't know a `join`, or if one phrase isn't translated yet. There's no general sentence for a phrase, and
nobody shows a mixture. It also shows English if it would have to change a value from outside to show it safely, by one letter: taking out invisible characters or cutting a long
address would hide a part of what the person reads and perhaps allows.

**[pinned]** What a person allows stands in the values, never in the choice of words: the address, the time, the amount, for whom. A reader checks its own
sentences for using every value that isn't `optional`. An optional value that is there and that the sentence doesn't use counts as an unknown code.

**[pinned]** In a phrase, a `thing` always has its `name`. The reader still prefers its own name for the id. A name or an address that a stranger
chose is sent as the English text has it, already cleaned. Where a text gets too long, the value is cut, never the sentence.

**[pinned]** The program's list has them under `phrases`, sorted by code, beside `causes`:

```
"phrases": [
  {
    "code": "always_allow_emails",
    "as": "button",
    "about": "The answer that allows every later email to this address.",
    "values": [
      {"name": "address", "type": "name"},
      {"name": "where", "type": "choice", "options": ["this_computer", "all_computers"]}
    ]
  }
]
```

`as` says where the text stands, because "missing" as a label is another word than "missing" in a sentence: `title`, `label`, `value` (the right side of a fact, such as
"Until you revoke it"), `button`, `sentence`, or `system_reason` (what follows "Alfonso is trying to" in a window of macOS, in the language of the system). A reader treats another word as
`sentence`. A code stands once in the whole file, as a cause or as a phrase. What holds for causes between two releases holds for phrases. An app isn't
held back by a phrase that it doesn't know, because the English text is always there.

**[pinned]** A program sends `words` only where the reader's contract says that it takes them. Where an unknown member is skipped, it sends them without asking.

## What isn't here

- **What stands on an approval card.** That's in the contract of Approvals. A card never shows a general sentence, an unknown
  code or a group beside "Allow": it's all in the person's language, or all in English.
- **Words.** The sentences and their translations live with the shared library.
- **What to do about it.** Buttons such as "Sign in again" belong to the words, keyed by module and
  code, so that each app opens its own page.

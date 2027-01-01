# Rocker privacy policy

Updated 1 January 2027. This policy covers Rocker for Windows, including version 0.3.0. Jobs and Rocker Map are available in later versions.

Rocker works without a Rocker account. It keeps your settings and history on your PC and doesn't send usage reports to the developers.

## What Rocker reads and saves

**Running apps and devices.** Rocker reads process names, resource use, installed apps, startup entries, and device information to show what's running and let you change settings. It saves local activity history so you can compare readings. If you enable microphone controls, Rocker checks which apps use the microphone and keeps a local history of that activity.

**Search.** Rocker indexes app names and file paths on your PC. It remembers items you open to rank results. Use **Clear history** in Search settings to remove that history. Clearing the history leaves the file index in place.

**Storage.** Rocker reads file and folder information, including names, paths, and sizes, to show where space went. It can refresh scans in the background while the tray app runs. For each drive it keeps the latest scan and one scan a week for up to a year.

**Clipboard history is off by default.** If you enable it, Rocker can save copied text and images, when you copied them, and the source app. Sensitive text such as a password can slip through its filters. Windows protects the key for saved clipboard content under your sign-in. Timestamps, sizes, and pin status can remain readable.

You can pause history, change how long to keep copies, or clear them in **Clipboard history**. Pinned items don't expire. Choose the option that includes pinned items to remove those too. When you paste, the receiving app gets the content you chose.

**Jobs.** If a local queue supplies `jobs.json`, Rocker reads it to show running and waiting jobs. The report can include project and chat titles, who reserved the PC, why, and how much memory or processor time a job needs. The queue writes the file locally. Rocker doesn't upload it or run commands from it.

**Rocker Map and Library.** Map saves your folder list, a snapshot of the map, and your last view. When compatible tools are present, it can read local chat history and file changes to show work on a project.

In folder mode, Library searches text from Markdown, plain text, and saved web pages in memory. Choose **Folders** to remove a project from view without deleting its files. If you configure an existing catalogue, Library reads that local database instead.

**Roadmap and Calendar** save the plans you enter, including titles, dates, times, and projects. They don't import events from an online calendar.

## When information leaves your PC

Choosing a web search passes your query to Firefox's configured search engine or opens DuckDuckGo in your default browser. Opening a link or a file hands it to your browser or another app. Those services and apps handle the information under their own policies.

The optional PowerShell installer contacts GitHub to download Rocker and check the download. GitHub receives the request, including your IP address. See [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).

## Where to find or remove your data

The installed app uses `%LOCALAPPDATA%\Rocker`. Uninstalling removes Rocker's clipboard history and storage scans but keeps settings and logs. Rocker Map uses a separate folder, `%LOCALAPPDATA%\Rocker Map`.

To remove remaining local data after uninstalling, close both apps and review these folders first. Save any plans or other files you want to keep before deleting them. A separate queue or catalogue may still keep its own records.

For privacy questions, [open an issue](../../issues) without personal details. Logs and screenshots can reveal file paths, app names, or copied text. For a sensitive report, follow the [private reporting instructions](SECURITY.md).

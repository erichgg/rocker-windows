# Library

Open Library and choose **Add folder**. Map and Library share the folder list. Remove a folder in Map to stop including it. Removing it leaves its files in place.

Library reads Markdown, plain text, and saved HTML from those folders and their subfolders. It looks for changes when you open the tab, change folders, or choose **Refresh** (F5). Titles, paths, and searchable text stay in memory. The saved folder list and view preference live under `%LOCALAPPDATA%\Rocker Map`.

Use Ctrl K to search titles, folder names, filenames, and text. Choose a folder or month in the sidebar or filter by file type. Select a row for its overview and file details. Press Enter or double-click to read it. Escape goes back. The file menu can open the original in its default application, show it in its folder, or copy its path.

## What gets included

The scanner reads UTF-8 documents up to 900,000 bytes each on local fixed drives. It skips hidden entries, redirected folders, offline files, common build directories, and files that look like credentials. It also applies Map’s privacy rules. Filename and text checks cannot identify every secret. Only choose folders whose contents you want to see here.

The reader displays saved web pages as text. It never loads remote images or runs page scripts. Pictures in Markdown must be local files within the selected tree. Library checks the bytes before displaying them. If a document changes, refresh before opening it. Opening an original in another application hands control to that application.

The scan stops at 15,000 documents, 200,000 directory entries, or roughly 64 MiB of searchable text. A status message explains when results are incomplete. Choose a smaller folder to narrow the scan. Images have separate limits of 12 MiB each and 96 MiB per scan.

## Compatible catalogues

Setting `PC_MAP_KNOWLEDGE` to an existing compatible catalogue selects the read-only database view instead. Its search and activity databases must be beside it. This mode keeps the catalogue’s approval, privacy, and availability checks. It never falls back to searching an unrelated profile. Leave the variable unset for local folder search.

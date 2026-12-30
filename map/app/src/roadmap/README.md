# Roadmap and Calendar

Open **Roadmap** in Map or press **Ctrl+3**. The Roadmap shortcut opens the list. The Calendar shortcut opens this week. A fresh install has no events. Both views use your own plans on this PC.

## Add your first plan

1. Choose **Add a plan** or press **Ctrl+N**.
2. Enter a title. The date defaults to the selected calendar day, or today in List. Use `YYYY-MM-DD` to change it.
3. Optionally enter a local time such as `14:30` and a project. Without a time, the plan appears in the Tasks row. A blank project uses **Personal**.
4. Choose **Save plan** or press **Enter**. **Esc** cancels. Saving returns to **Mine** in **Upcoming**, with the saved date selected on the calendar.

Use **Month**, **Week**, **Day**, or **List** to see the same plans. Weeks start on Sunday. Select a day to see its time bars, then choose **Agenda** for a list. Page Up and Page Down move by the current interval. **Today** jumps back. **Ctrl+K** searches. **Alt+Left** goes back.

## Where the plans live

Your first save creates `%LOCALAPPDATA%\Rocker Map\roadmap.json`. Roadmap stores the file as plain text under your Windows account. It doesn't send invitations, run jobs, or sync with a calendar service.

To reschedule or finish a plan, open the file in a text editor. Change its `due` date or time, or set `state` to `"done"` to take it off the upcoming list. Keep the item ID unchanged. Roadmap checks for file changes every four seconds while open. If it can't read a changed file, it warns you and keeps the last list it could read.

## Use an existing list

To view a different file, exit Map, set the `PC_MAP_ROADMAP` environment variable to its full path, and reopen Map. This is read-only mode. Remove the variable and restart Map to return to your own plans.

Here's a complete version 1 example. Save it as UTF-8 JSON. Select the example date or choose **List** to find the item.

```json
{
  "format": 1,
  "sources": {},
  "items": [
    {
      "id": "example:1",
      "source": "example",
      "title": "Review the first layout",
      "project": "Harbor",
      "owner": "You",
      "with": "You",
      "starts": "somebody",
      "state": "planned",
      "due": { "day": "2027-01-05", "time": "14:30" },
      "private": false
    }
  ]
}
```

Use a unique ID for each item. The top-level `you` field can name the owner to treat as **You**. Without it, Map also recognises the Windows user name.

If `private` is true or absent, Roadmap hides the item's details. A name and date can still be visible. When Map hides a linked chat, Roadmap replaces the title with **Private item** and excludes hidden text from search. These display rules don't encrypt the file.

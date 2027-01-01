using System.Globalization;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly StackPanel browsePage = new() { Spacing = 12 };
    private readonly StackPanel recordPage = new() { Spacing = 12 };
    private readonly StackPanel reviewPage = new() { Spacing = 12 };
    private readonly List<ProgressBar> queryActivity = [];
    private JsonElement database;
    private int? selectedRecord;
    private int firstField;
    private ListView? browseRows;
    private ScrollViewer? reviewScroll;
    private TextBox? tableFilter, columnFilter;
    private string tableSearch = "", columnSearch = "";
    private bool stagedOnly;
    private bool working, editing, choosing;
    private bool Occupied => working || editing || choosing;
    private ulong Revision => database.ValueKind == JsonValueKind.Object ? database.GetProperty("revision").GetUInt64() : 0;
    private int Pending => database.ValueKind == JsonValueKind.Object ? database.GetProperty("count").GetInt32() : 0;
    private bool HasDatabase => database.ValueKind == JsonValueKind.Object && database.TryGetProperty("path", out _);

    private static StackPanel Stack(params UIElement[] children)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var child in children) panel.Children.Add(child);
        return panel;
    }

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static string Text(JsonElement data, string key) => data.GetProperty(key).ToString();
    private static TextBlock Detail(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private static TextBlock Literal(string text) => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true, FontFamily = new FontFamily("Consolas")
    };

    private static bool Numeric(string text)
    {
        var value = text.AsSpan(text.StartsWith("* ", StringComparison.Ordinal) ? 2 : 0);
        return value.StartsWith("INTEGER ", StringComparison.Ordinal) || value.StartsWith("REAL ", StringComparison.Ordinal) ||
            double.TryParse(value, NumberStyles.Float, CultureInfo.InvariantCulture, out _);
    }

    private static TextBlock DatabaseValue(string text)
    {
        var cell = RustyUi.Cell(text, Numeric(text), text == "NULL");
        cell.FontFamily = new FontFamily("Consolas");
        cell.FontSize = 13;
        return cell;
    }
    private static ScrollViewer Scroll(FrameworkElement content, double height = double.PositiveInfinity) =>
        new() { Content = content, MaxHeight = height };
    private Button Link(string label, int index) => ActionButton(label, () => { GoTo(index); return Task.CompletedTask; });

    private ScrollViewer Surface(StackPanel content, string name)
    {
        var meter = new ProgressBar { Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(meter, name);
        queryActivity.Add(meter);
        return Scroll(Stack(meter, content));
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () => !Occupied && await AllowDiscard("Close Query?");
        ReceivePathsAsync = OpenSelection;
        EnableDrop();
        void Shortcut(VirtualKey key, Func<Task> action, VirtualKeyModifiers modifiers = VirtualKeyModifiers.Control) =>
            AddAccelerator(key, modifiers, async () => { if (!Occupied) await GuardAsync(action); });
        Shortcut(VirtualKey.O, () => Replace("open"));
        Shortcut(VirtualKey.F5, () => Replace("reload"), VirtualKeyModifiers.None);
        Shortcut(VirtualKey.PageUp, () => TurnPage(-1));
        Shortcut(VirtualKey.PageDown, () => TurnPage(1));
        AddAccelerator(VirtualKey.S, VirtualKeyModifiers.Control, () => { if (!Occupied) GoTo(2); });
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (Occupied) return;
            var filter = hostIndex == 1 ? columnFilter : tableFilter;
            if (filter == null) return;
            if (hostIndex == 2) GoTo(0);
            filter.Focus(FocusState.Keyboard);
            filter.SelectAll();
            filter.StartBringIntoView();
        });
        AddPage("Browse", "\uE8A5", Surface(browsePage, "Reading database"), commands:
            RustyUi.Toolbar(ActionButton("Reload", () => Replace("reload")), ActionButton("Close file", () => Replace("close")),
                ActionButton("Open database", () => Replace("open"), true)));
        AddPage("Record", "\uE70F", Surface(recordPage, "Preparing record"), ShowRecord, RustyUi.Toolbar(Link("Browse", 0), Link("Review edits", 2)));
        reviewScroll = Surface(reviewPage, "Checking edits");
        AddPage("Review", "\uE8BD", reviewScroll, ShowReview, Link("Browse", 0));
        ShowBrowse();
    }

    private async Task<JsonElement> Send(object request)
    {
        if (working) throw new InvalidOperationException("Finish the current database operation first.");
        working = true;
        bool wasDialog = hostDialog;
        hostDialog = true;
        foreach (var meter in queryActivity) { meter.Visibility = Visibility.Visible; meter.IsIndeterminate = true; }
        try { return await CallAsync(request); }
        finally
        {
            foreach (var meter in queryActivity) { meter.Visibility = Visibility.Collapsed; meter.IsIndeterminate = false; }
            hostDialog = wasDialog;
            working = false;
        }
    }

    private Task<bool> AllowDiscard(string title) => Pending == 0 ? Task.FromResult(true)
        : ConfirmAsync(title, $"Discard {Pending} staged cell edits from memory? No database writes will be made.", "Discard");

    private async Task Replace(string op)
    {
        if (Occupied) return;
        if (op == "open")
        {
            string? path;
            choosing = true;
            try { path = await OpenFileAsync(); }
            finally { choosing = false; }
            if (path != null) await OpenSelection([path]);
            return;
        }
        if (!HasDatabase) { Notify("Open a local SQLite file first."); return; }
        await SwitchDatabase(op, null);
    }

    private async Task SwitchDatabase(string op, string[]? paths)
    {
        if (Occupied) throw new InvalidOperationException("Finish the current database operation first.");
        if (!await AllowDiscard("Discard staged edits before continuing?")) return;
        database = await Send(new { op, paths, revision = Revision, discard = true });
        selectedRecord = null;
        columnFilter = null;
        firstField = 0;
        tableSearch = columnSearch = "";
        stagedOnly = false;
        ShowBrowse();
        GoTo(0);
    }

    private Task TurnPage(int direction)
    {
        if (hostIndex != 0 || !HasDatabase || !database.TryGetProperty("page", out var page)) return Task.CompletedTask;
        long offset = page.GetProperty("offset").GetInt64();
        if (direction < 0 ? offset == 0 : !page.GetProperty("more").GetBoolean()) return Task.CompletedTask;
        return Browse(database.GetProperty("selected").GetInt32(), offset + direction * database.GetProperty("page_size").GetInt32());
    }

    private async Task Browse(int table, long offset)
    {
        int? old = database.GetProperty("selected").ValueKind == JsonValueKind.Number ? database.GetProperty("selected").GetInt32() : null;
        database = await Send(new { op = "browse", revision = Revision, table, offset });
        if (table != old) firstField = 0;
        selectedRecord = null;
        columnFilter = null;
        columnSearch = "";
        ShowBrowse();
    }

    private void ShowBrowse()
    {
        browsePage.Children.Clear();
        browseRows = null;
        tableFilter = null;
        if (!HasDatabase)
        {
            browsePage.Children.Add(RustyUi.Empty("\uE8A5", "Drop a local SQLite 3 database here",
                "Use Ctrl+O to choose an existing file. Close other writers first. Query will not open a live write-ahead log."));
            browsePage.Children.Add(Hint("Edits stay in memory until you confirm a transaction. Ctrl+S opens Review and never writes to the file. Keep a backup."));
            return;
        }
        var catalog = database.GetProperty("catalog");
        int selected = database.GetProperty("selected").ValueKind == JsonValueKind.Number ? database.GetProperty("selected").GetInt32() : -1;
        var path = Hint(Text(database, "path"));
        path.IsTextSelectionEnabled = true;
        if (catalog.GetArrayLength() == 0)
        {
            browsePage.Children.Add(path);
            browsePage.Children.Add(RustyUi.Empty("\uE8A5", "No user tables or views", "Open a different database or use F5 to reload this file."));
            return;
        }
        var filter = tableFilter = new TextBox { Header = "Filter  ·  Ctrl+F", Text = tableSearch, PlaceholderText = "Table or view name" };
        var tables = new ComboBox { Header = "Tables and views", HorizontalAlignment = HorizontalAlignment.Stretch,
            PlaceholderText = "No matching objects" };
        int[] indices = [];
        var clear = IconButton("\uE711", "Clear object filter");
        clear.Click += (_, _) => { filter.Text = ""; filter.Focus(FocusState.Keyboard); };
        var open = ActionButton("Show", OpenTable, true);
        clear.VerticalAlignment = open.VerticalAlignment = VerticalAlignment.Bottom;
        void Filter()
        {
            tableSearch = filter.Text;
            indices = Enumerable.Range(0, catalog.GetArrayLength())
                .Where(i => Text(catalog[i], "name").Contains(tableSearch.Trim(), StringComparison.OrdinalIgnoreCase)).ToArray();
            tables.Header = $"Tables and views   ·   {indices.Length} of {catalog.GetArrayLength()}";
            tables.ItemsSource = indices.Select(i => $"{Text(catalog[i], "name")}   ·   {Text(catalog[i], "kind")}" +
                (catalog[i].GetProperty("without_rowid").GetBoolean() ? "   ·   WITHOUT ROWID" : "")).ToArray();
            tables.SelectedIndex = indices.Length == 0 ? -1 : Math.Max(0, Array.IndexOf(indices, selected));
            clear.Visibility = ShowIf(tableSearch.Length > 0);
            open.IsEnabled = indices.Length > 0;
        }
        filter.TextChanged += (_, _) => Filter();
        Filter();
        async Task OpenTable()
        {
            if (tables.SelectedIndex < 0) { Notify("Choose a table or view."); return; }
            await Browse(indices[tables.SelectedIndex], 0);
        }
        filter.KeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter || Occupied) return;
            args.Handled = true;
            await GuardAsync(OpenTable);
        };
        var selector = RustyUi.Pair(Row(new Grid(), filter, clear), Row(new Grid(), tables, open), 590, .68);
        browsePage.Children.Add(Card(Stack(Scroll(path, 60), selector)));
        if (Text(database, "issue") is { Length: > 0 } issue)
            browsePage.Children.Add(new InfoBar { IsOpen = true, IsClosable = false, Message = issue, Severity = InfoBarSeverity.Warning });
        if (!database.TryGetProperty("page", out var page)) return;
        var rows = page.GetProperty("rows");
        var columns = page.GetProperty("columns");
        long offset = page.GetProperty("offset").GetInt64();
        int size = database.GetProperty("page_size").GetInt32();
        var first = ActionButton("First", () => Browse(selected, 0));
        var prev = ActionButton("Previous", () => Browse(selected, Math.Max(0, offset - size)));
        var next = ActionButton("Next", () => Browse(selected, offset + size));
        first.IsEnabled = prev.IsEnabled = offset > 0;
        next.IsEnabled = page.GetProperty("more").GetBoolean();
        string range = rows.GetArrayLength() == 0 ? "No rows" : $"Rows {offset + 1:N0}–{offset + rows.GetArrayLength():N0}";
        var name = Heading(Text(page, "name"));
        ToolTipService.SetToolTip(name, name.Text);
        var table = Stack(RustyUi.Pair(Stack(name, Hint($"{range}  ·  {columns.GetArrayLength()} columns")),
            RustyUi.Toolbar(first, prev, next, Link($"Review edits ({Pending})", 2)), 645, .69));
        if (Text(page, "reason") is { Length: > 0 } reason)
            table.Children.Add(RustyUi.Inset(Hint($"Read-only  ·  {reason}")));
        if (rows.GetArrayLength() == 0)
            table.Children.Add(RustyUi.Empty("\uE8A5", "No rows on this page", offset == 0
                ? "Choose another table or view, or reload the database." : "Use First or Previous to return to an earlier page."));
        else
        {
            table.Children.Add(BrowseGrid(columns, rows, offset));
            table.Children.Add(Hint("Select a row to inspect it. * marks staged values. Ctrl+PgUp / PgDn changes pages. Ctrl+S reviews only. F5 reloads."));
        }
        browsePage.Children.Add(Card(table));
    }

    private StackPanel BrowseGrid(JsonElement columns, JsonElement rows, long offset)
    {
        const int groupSize = 8;
        int count = columns.GetArrayLength();
        if (firstField >= count) firstField = 0;
        var surface = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var result = Stack();
        var previous = IconButton("\uE76B", "Previous columns");
        var next = IconButton("\uE76C", "Next columns");
        var range = Caption("");
        var jump = new ComboBox { PlaceholderText = "Go to column", HorizontalAlignment = HorizontalAlignment.Stretch,
            ItemsSource = columns.EnumerateArray().Select((name, i) => $"{i + 1}. {name}").ToArray() };
        AutomationProperties.SetName(jump, "Go to column");
        if (count > groupSize)
            result.Children.Add(Row(RustyUi.Toolbar(previous, next), jump, range));
        result.Children.Add(surface);

        void Draw(int? target = null)
        {
            var shown = Enumerable.Range(firstField, Math.Min(groupSize, count - firstField)).ToArray();
            previous.IsEnabled = firstField > 0;
            next.IsEnabled = firstField + groupSize < count;
            range.Text = $"Fields {firstField + 1}–{firstField + shown.Length} of {count}";
            Grid Line(string number, TextBlock[] cells)
            {
                var index = RustyUi.Cell(number, true, true);
                index.Width = 68;
                return Row(index, RustyUi.Cells(cells.Select(cell => ((FrameworkElement)cell, 1d)).ToArray()), new Grid());
            }
            var titles = shown.Select(c =>
            {
                var first = rows.EnumerateArray().Select(row => row.GetProperty("cells")[c].ToString())
                    .FirstOrDefault(value => value is not "NULL" and not "* NULL");
                return RustyUi.Cell(columns[c].ToString(), first != null && Numeric(first), true);
            }).ToArray();
            var heading = RustyUi.Inset(Line("Row", titles));
            heading.Padding = new Thickness(12, 7, 14, 7);
            var grid = browseRows = new ListView { SelectionMode = ListViewSelectionMode.Single, IsItemClickEnabled = true,
                ItemContainerStyle = StyleFor("ResultItem"), MaxHeight = 520 };
            AutomationProperties.SetName(grid, "Rows. Activate a row to inspect the record.");
            grid.ItemClick += (_, args) =>
            {
                if (Occupied) return;
                selectedRecord = (int)((Grid)args.ClickedItem).Tag;
                columnSearch = "";
                stagedOnly = false;
                GoTo(1);
            };
            for (int n = 0; n < rows.GetArrayLength(); n++)
            {
                var row = rows[n];
                string number = $"{offset + n + 1}{(row.GetProperty("staged").GetBoolean() ? " *" : "")}";
                var values = shown.Select(c => DatabaseValue(row.GetProperty("cells")[c].ToString())).ToArray();
                var line = Line(number, values);
                line.Tag = n;
                if (Text(row, "reason") is { Length: > 0 } reason) ToolTipService.SetToolTip(line, reason);
                AutomationProperties.SetName(line, $"Row {number}. " +
                    string.Join("; ", titles.Select((title, i) => $"{title.Text}: {values[i].Text}")));
                grid.Items.Add(line);
            }
            grid.SelectedIndex = selectedRecord ?? -1;
            var sheet = Stack(heading, grid);
            sheet.Spacing = 2;
            sheet.MinWidth = 114 + shown.Length * 132;
            var scroller = new ScrollViewer { Content = sheet,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollMode = ScrollMode.Enabled,
                VerticalScrollBarVisibility = ScrollBarVisibility.Disabled, VerticalScrollMode = ScrollMode.Disabled };
            scroller.SizeChanged += (_, args) => sheet.Width = Math.Max(sheet.MinWidth, args.NewSize.Width);
            if (target.HasValue)
            {
                var column = titles[target.Value - firstField];
                scroller.Loaded += (_, _) => column.StartBringIntoView();
            }
            surface.Content = scroller;
        }
        previous.Click += (_, _) =>
        {
            if (Occupied || firstField < groupSize) return;
            jump.SelectedIndex = -1;
            firstField -= groupSize;
            Draw();
        };
        next.Click += (_, _) =>
        {
            if (Occupied || firstField + groupSize >= count) return;
            jump.SelectedIndex = -1;
            firstField += groupSize;
            Draw();
        };
        jump.SelectionChanged += (_, _) =>
        {
            if (jump.SelectedIndex < 0 || Occupied) return;
            firstField = jump.SelectedIndex / groupSize * groupSize;
            Draw(jump.SelectedIndex);
        };
        Draw();
        return result;
    }

    private async Task ShowRecord()
    {
        recordPage.Children.Clear();
        columnFilter = null;
        if (selectedRecord is not int row)
        {
            recordPage.Children.Add(RustyUi.Empty("\uE70F", "No record selected", "Choose a row on Browse to inspect its columns and typed values."));
            recordPage.Children.Add(Link("Browse", 0));
            return;
        }
        if (browseRows != null)
        {
            browseRows.SelectedIndex = row;
            browseRows.ScrollIntoView(browseRows.Items[row]);
        }
        var data = await Send(new { op = "record", revision = Revision, row });
        var tableName = Heading(Text(data, "name"));
        ToolTipService.SetToolTip(tableName, tableName.Text);
        var page = database.GetProperty("page");
        int count = page.GetProperty("rows").GetArrayLength();
        long offset = page.GetProperty("offset").GetInt64();
        async Task Adjacent(int delta)
        {
            if (Occupied) return;
            int next = row + delta;
            if (next < 0 || next >= count)
            {
                string filter = columnSearch;
                await Browse(database.GetProperty("selected").GetInt32(), offset + delta * database.GetProperty("page_size").GetInt32());
                if (!database.TryGetProperty("page", out var other) || other.GetProperty("rows").GetArrayLength() == 0)
                {
                    GoTo(0);
                    return;
                }
                next = delta < 0 ? other.GetProperty("rows").GetArrayLength() - 1 : 0;
                columnSearch = filter;
            }
            selectedRecord = next;
            await ShowRecord();
        }
        var previous = ActionButton("Previous record", () => Adjacent(-1));
        previous.IsEnabled = row > 0 || offset > 0;
        var next = ActionButton("Next record", () => Adjacent(1));
        next.IsEnabled = row + 1 < count || page.GetProperty("more").GetBoolean();
        var details = Stack(RustyUi.Pair(Row(new Grid(), tableName, RustyUi.Badge($"Row {Text(data, "number")}")),
            RustyUi.Toolbar(previous, next), 620, 1.2));
        if (Text(data, "key").Length > 0) details.Children.Add(Scroll(Literal(Text(data, "key")), 90));
        if (Text(data, "reason").Length > 0) details.Children.Add(Hint($"Read-only  ·  {Text(data, "reason")}"));
        recordPage.Children.Add(RustyUi.Inset(details));
        var filter = columnFilter = new TextBox { PlaceholderText = "Filter columns  ·  Ctrl+F", Text = columnSearch };
        AutomationProperties.SetName(filter, "Filter columns");
        var onlyEdits = new CheckBox { Content = "Staged only", IsChecked = stagedOnly };
        var results = Caption("");
        var fields = data.GetProperty("fields");
        bool compare = fields.EnumerateArray().Any(f => f.GetProperty("staged").GetBoolean());
        Grid FieldLine(FrameworkElement field, FrameworkElement original, FrameworkElement staged) => compare
            ? RustyUi.Cells((field, 1.15), (original, 1), (staged, 1))
            : RustyUi.Cells((field, 1), (original, 1.5));
        var header = RustyUi.Inset(FieldLine(Caption("Column and type"), Caption("Original"), Caption("Staged")));
        header.Padding = new Thickness(12, 6, 14, 6);
        var list = new ListView { Header = header, MaxHeight = 520, SelectionMode = ListViewSelectionMode.None,
            ItemContainerStyle = StyleFor("ResultItem"), IsItemClickEnabled = true };
        AutomationProperties.SetName(list, "Record fields. Select a field to inspect or stage a value.");
        var empty = RustyUi.Empty("\uE721", "No matching columns", "Clear the filter or turn off Staged only to see other fields.");
        void Filter()
        {
            columnSearch = filter.Text;
            list.Items.Clear();
            foreach (var column in fields.EnumerateArray())
            {
                string name = Text(column, "name");
                bool changed = column.GetProperty("staged").GetBoolean();
                if (stagedOnly && !changed || !name.Contains(columnSearch.Trim(), StringComparison.OrdinalIgnoreCase)) continue;
                string flags = column.GetProperty("key").GetBoolean() ? "   •   Key" : column.GetProperty("generated").GetBoolean() ? "   •   Generated" : "";
                if (column.GetProperty("required").GetBoolean()) flags += "   •   Required";
                string declared = Text(column, "declared") + flags;
                var field = Stack(RustyUi.Cell((changed ? "* " : "") + name), RustyUi.Cell(declared, muted: true));
                field.Spacing = 2;
                string before = Text(column, "before");
                string after = changed ? Text(column, "after") : "";
                var item = FieldLine(field, DatabaseValue(before), DatabaseValue(after));
                string title = $"{name} · {declared}\nOriginal: {before}" + (changed ? $"\nStaged: {after}" : "");
                ToolTipService.SetToolTip(item, title);
                AutomationProperties.SetName(item, title);
                item.Tag = column.GetProperty("index").GetInt32();
                list.Items.Add(item);
            }
            results.Text = $"{list.Items.Count} of {fields.GetArrayLength()} fields   ·   {Pending} edits staged across the database";
            empty.Visibility = ShowIf(list.Items.Count == 0);
            list.Visibility = ShowIf(list.Items.Count > 0);
        }
        filter.TextChanged += (_, _) => Filter();
        onlyEdits.Click += (_, _) => { stagedOnly = onlyEdits.IsChecked == true; Filter(); };
        filter.KeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter || Occupied || list.Items.Count == 0) return;
            args.Handled = true;
            if (list.Items.Count == 1) await GuardAsync(() => Edit(row, null, (int)((Grid)list.Items[0]).Tag));
            else list.Focus(FocusState.Keyboard);
        };
        list.ItemClick += async (_, args) => await GuardAsync(() => Edit(row, null, (int)((Grid)args.ClickedItem).Tag));
        Filter();
        var clear = ActionButton("Clear filter", () =>
        {
            onlyEdits.IsChecked = stagedOnly = false;
            filter.Text = "";
            Filter();
            filter.Focus(FocusState.Keyboard);
            return Task.CompletedTask;
        });
        recordPage.Children.Add(Card(Stack(RustyUi.Pair(filter, RustyUi.Toolbar(onlyEdits, clear), 510, 1.4), results,
            empty, list, Hint("Select a field to inspect its typed value or stage a change."))));
    }

    private static void CopyOriginal(string text)
    {
        var data = new DataPackage();
        data.SetText(text);
        if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
            throw new InvalidOperationException("Cannot copy to clipboard.");
    }

    private static Border TypedValue(string label, string text, double height)
    {
        var value = Literal(text);
        if (Numeric(text)) value.TextAlignment = TextAlignment.Right;
        var scroll = Scroll(value, height);
        AutomationProperties.SetName(scroll, label);
        return RustyUi.Inset(Stack(Caption(label), scroll));
    }

    private async Task Edit(int? row, int? change, int column, Func<Task>? refreshReview = null)
    {
        if (Occupied || hostDialog) return;
        var revision = Revision;
        var data = await Send(new { op = "field", revision, row, change, column });
        string reason = Text(data, "reason");
        string original = Text(data, "raw");
        var kinds = data.GetProperty("kinds").EnumerateArray().Select(k => k.ToString()).ToArray();
        var type = new ComboBox { Header = "Storage class", ItemsSource = kinds,
            SelectedIndex = Array.IndexOf(kinds, Text(data, "kind")), HorizontalAlignment = HorizontalAlignment.Stretch };
        string breaks = original.Contains("\r\n") ? "\r\n" : original.Contains('\r') ? "\r" : "\n";
        string Normalize(string text) => text.Replace("\r\n", "\n").Replace('\r', '\n').Replace("\n", breaks);
        // A WinUI TextBox normalizes line endings and cannot display embedded NULs verbatim.
        bool escaped = original.Contains('\0') || Normalize(original) != original;
        var literal = new CheckBox { Content = new TextBlock { Text = "Edit as a JSON string with escapes", TextWrapping = TextWrapping.Wrap }, IsChecked = escaped };
        var raw = new TextBox { Header = "Value", AcceptsReturn = true, IsSpellCheckEnabled = false,
            FontFamily = new FontFamily("Consolas"), Height = 140, MaxLength = 65536, TextWrapping = TextWrapping.Wrap,
            Text = escaped ? JsonSerializer.Serialize(original) : original };
        string initialText = raw.Text;
        string EditedText()
        {
            if (raw.Text == initialText) return original;
            if (type.SelectedItem?.ToString() != "TEXT") return raw.Text;
            return escaped
                ? JsonSerializer.Deserialize<string>(raw.Text) ?? throw new JsonException()
                : Normalize(raw.Text);
        }
        var notice = Hint("");
        const string invalidString = "Enter a JSON string in double quotes. Use \\n for a line break, \\r for carriage return and \\\" for a quote.";
        string TextHelp()
        {
            try
            {
                string ending = breaks switch { "\r\n" => "CRLF", "\r" => "CR", _ => "LF" };
                string syntax = escaped ? "Use double quotes and JSON escapes." : $"Blank means empty text. Line breaks: {ending}.";
                return $"{syntax}   {System.Text.Encoding.UTF8.GetByteCount(EditedText()):N0} / 8,192 UTF-8 bytes.";
            }
            catch (JsonException) { return invalidString; }
        }
        void TypeChanged()
        {
            string kind = type.SelectedItem?.ToString() ?? "";
            raw.IsEnabled = kind != "NULL";
            raw.TextAlignment = kind is "INTEGER" or "REAL" ? TextAlignment.Right : TextAlignment.Left;
            literal.Visibility = ShowIf(kind == "TEXT");
            notice.Text = kind switch
            {
                "NULL" => "SQL NULL is not the text “NULL”.",
                "TEXT" => TextHelp(),
                "BLOB" => "Hexadecimal byte pairs. Spaces are ignored. Blank means an empty BLOB.",
                "INTEGER" => "Enter a signed 64-bit integer.",
                _ => "Enter a finite real number."
            };
        }
        literal.Click += (_, _) =>
        {
            string value;
            try { value = EditedText(); }
            catch (JsonException) { literal.IsChecked = escaped; notice.Text = invalidString; return; }
            if (escaped && (value.Contains('\0') || value != Normalize(value)))
            {
                literal.IsChecked = true;
                notice.Text = "Keep escaped mode for embedded NULs or different line endings.";
                return;
            }
            original = value;
            escaped = literal.IsChecked == true;
            raw.Text = escaped ? JsonSerializer.Serialize(value) : value;
            initialText = raw.Text;
            TypeChanged();
        };
        type.SelectionChanged += (_, _) => TypeChanged();
        raw.TextChanged += (_, _) => TypeChanged();
        TypeChanged();
        var body = Stack(TypedValue("Original value", Text(data, "original"), 106));
        if (data.GetProperty("copy").ValueKind == JsonValueKind.String)
            body.Children.Add(ActionButton("Copy original", () => { CopyOriginal(Text(data, "copy")); return Task.CompletedTask; }));
        if (reason.Length == 0) body.Children.Add(Stack(type, literal, raw, notice));
        else body.Children.Add(Hint($"Read-only  ·  {reason}"));
        var error = Detail("");
        body.Children.Add(error);
        var dialog = new ContentDialog { XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme,
            Title = Text(data, "title"), Content = Scroll(body),
            SecondaryButtonText = data.GetProperty("staged").ValueKind == JsonValueKind.Number ? "Undo staged value" : "",
            PrimaryButtonText = reason.Length == 0 ? "Stage value" : "", CloseButtonText = reason.Length == 0 ? "Cancel" : "Close" };
        hostDialog = editing = true;
        try
        {
            while (true)
            {
                var action = await dialog.ShowAsync();
                if (action == ContentDialogResult.None) return;
                try
                {
                    database = action == ContentDialogResult.Secondary
                        ? await Send(new { op = "undo", revision, change = data.GetProperty("staged").GetInt32(), column })
                        : await Send(new { op = "stage", revision, row, change, column,
                            kind = type.SelectedItem?.ToString(), raw = EditedText() });
                    break;
                }
                catch (JsonException) { error.Text = invalidString; }
                catch (PreviewException ex) when (!ex.Disconnected) { error.Text = ex.Message; }
            }
        }
        finally { hostDialog = editing = false; }
        if (Revision == revision) return;
        ShowBrowse();
        if (refreshReview != null) await refreshReview(); else await ShowRecord();
        Notify($"{Pending} cell edits staged in memory. The file has not changed.");
    }

    private Task ShowReview() => ReviewAt(0);

    private async Task ReviewAt(int offset)
    {
        if (Pending == 0)
        {
            reviewPage.Children.Clear();
            reviewPage.Children.Add(RustyUi.Empty("\uE8BD", "No staged edits",
                "Choose a row on Browse and stage a value in Record to compare it with the original here."));
            return;
        }
        var revision = Revision;
        var data = await Send(new { op = "review", revision, offset });
        int size = data.GetProperty("page_size").GetInt32();
        int last = Math.Min(offset + size, Pending);
        var unseen = data.GetProperty("unseen");
        reviewPage.Children.Clear();
        reviewScroll?.ChangeView(null, 0, null, true);
        var discard = ActionButton("Discard all", async () =>
        {
            if (!await AllowDiscard("Discard all pending edits?")) return;
            database = await Send(new { op = "discard", revision, discard = true });
            ShowBrowse();
            await ShowReview();
        });
        var proceed = unseen.ValueKind == JsonValueKind.Number
            ? ActionButton("Review remaining edits", () => ReviewAt(unseen.GetInt32()), true)
            : ActionButton("Confirm edits", () => ConfirmWrite(data), true);
        reviewPage.Children.Add(Card(Stack(RustyUi.Pair(Heading($"{Pending} cell edits across {Text(data, "rows")} rows"),
            RustyUi.Toolbar(discard, proceed), 680), Scroll(Detail(Text(data, "path")), 90),
            Hint("Review every page. Only Write edits in the confirmation dialog modifies this file."))));
        Panel Pages()
        {
            var prev = ActionButton("Previous", () => ReviewAt(offset - size));
            var next = ActionButton("Next", () => ReviewAt(offset + size));
            prev.IsEnabled = offset > 0;
            next.IsEnabled = last < Pending;
            return RustyUi.Toolbar(prev, next, RustyUi.Badge($"Edits {offset + 1}–{last} of {Pending}"));
        }
        if (Pending > size) reviewPage.Children.Add(Pages());
        Task Refresh() => ReviewAt(Pending > offset ? offset : Math.Max(0, offset - size));
        foreach (var change in data.GetProperty("edits").EnumerateArray())
        {
            int index = change.GetProperty("change").GetInt32(), column = change.GetProperty("column").GetInt32();
            var undo = ActionButton("Undo", async () =>
            {
                database = await Send(new { op = "undo", revision, change = index, column });
                ShowBrowse();
                await Refresh();
            });
            var compare = RustyUi.Pair(TypedValue("Original", Text(change, "before"), 215),
                TypedValue("Proposed", Text(change, "after"), 215), 580);
            var field = Heading($"{Text(change, "table")}  ·  {Text(change, "field")}");
            field.TextWrapping = TextWrapping.Wrap;
            var editActions = RustyUi.Toolbar(ActionButton("Revise", () => Edit(null, index, column, Refresh)), undo);
            reviewPage.Children.Add(Card(Stack(Row(new Grid(), field, editActions),
                Scroll(Literal(Text(change, "key")), 70), compare)));
        }
        if (Pending > size) reviewPage.Children.Add(Pages());
    }

    private async Task ConfirmWrite(JsonElement review)
    {
        if (Occupied || hostDialog || review.GetProperty("revision").GetUInt64() != Revision) return;
        var acknowledge = new CheckBox { Content = new TextBlock { Text = "I reviewed the values and have a backup if needed.", TextWrapping = TextWrapping.Wrap } };
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme, Title = "Write to this database?",
            Content = Scroll(Stack(RustyUi.Inset(Scroll(Literal(Text(review, "path")), 100)),
                Detail($"Commit {Text(review, "count")} edits across {Text(review, "rows")} rows in one transaction. A conflict stops the write. A successful commit cannot be undone."), acknowledge)),
            PrimaryButtonText = "Write edits", IsPrimaryButtonEnabled = false, CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close
        };
        acknowledge.Checked += (_, _) => dialog.IsPrimaryButtonEnabled = true;
        acknowledge.Unchecked += (_, _) => dialog.IsPrimaryButtonEnabled = false;
        hostDialog = editing = true;
        try
        {
            if (await dialog.ShowAsync() != ContentDialogResult.Primary || acknowledge.IsChecked != true) return;
            database = await Send(new { op = "commit", revision = review.GetProperty("revision").GetUInt64(),
                path = Text(review, "path"), count = review.GetProperty("count").GetInt32(), acknowledged = true });
        }
        finally { hostDialog = editing = false; }
        selectedRecord = null;
        ShowBrowse();
        GoTo(0);
        Notify(Text(database, "committed"), HasDatabase ? InfoBarSeverity.Success : InfoBarSeverity.Warning);
    }
}

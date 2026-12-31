using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private Task OpenSelection(string[] paths)
    {
        if (paths.Length != 1 || !LocalInputPaths(paths))
            throw new InvalidDataException("Choose one existing SQLite file on a local drive.");
        return SwitchDatabase("open", paths);
    }

    private void EnableDrop()
    {
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            args.AcceptedOperation = Occupied || hostDialog ? DataPackageOperation.None : DataPackageOperation.Copy;
            args.DragUIOverride.Caption = "Browse a local SQLite database";
        };
        Root.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            if (Occupied || hostDialog || hostCheckingClose) return;
            await GuardAsync(async () =>
            {
                string path;
                var deferral = args.GetDeferral();
                try
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    if (items.Count != 1 || items[0] is not StorageFile file || string.IsNullOrWhiteSpace(file.Path))
                        throw new InvalidDataException("Drop one local database file, not a folder.");
                    path = file.Path;
                }
                finally { deferral.Complete(); }
                if (!hostClosing && !hostCheckingClose && !hostDialog) await OpenSelection([path]);
            });
        };
    }
}

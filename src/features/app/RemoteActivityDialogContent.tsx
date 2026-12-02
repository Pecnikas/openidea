import { useT } from "@/platform/i18n";
import { Dialog } from "@/ui";
import { RemoteActivityView } from "@/features/remote-activity/RemoteActivityView";
import { useRemoteActivityDialog } from "./RemoteActivityDialog";

export function RemoteActivityDialogContent() {
  const t = useT();
  const open = useRemoteActivityDialog((s) => s.open);
  return (
    <Dialog
      open={open}
      onClose={() => useRemoteActivityDialog.setState({ open: false })}
      title={t("app.remoteActivity.title")}
      width={900}
    >
      <div style={{ height: 480 }}>
        <RemoteActivityView />
      </div>
    </Dialog>
  );
}

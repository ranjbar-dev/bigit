import { AdminArea } from "@/features/admin/area";
import { OutboundRequests } from "@/features/webhooks/outbound";
export default function Page() {
  return (
    <AdminArea title="Outbound requests">
      <OutboundRequests />
    </AdminArea>
  );
}

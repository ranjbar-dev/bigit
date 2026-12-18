import { AdminArea } from "@/features/admin/area";
import { OutboundRequests } from "@/features/webhooks/outbound";

export const metadata = {
  title: "Outbound requests · Settings · Admin Area · BGit",
};
export default function Page() {
  return (
    <AdminArea title="Outbound requests">
      <OutboundRequests />
    </AdminArea>
  );
}

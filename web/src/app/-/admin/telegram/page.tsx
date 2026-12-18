import { AdminArea } from "@/features/admin/area";
import { TelegramBot } from "@/features/admin/telegram";

export const metadata = { title: "Telegram · Settings · Admin Area · BGit" };
export default function Page() {
  return (
    <AdminArea title="Telegram">
      <TelegramBot />
    </AdminArea>
  );
}

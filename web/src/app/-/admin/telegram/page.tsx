import { AdminArea } from "@/features/admin/area";
import { TelegramBot } from "@/features/admin/telegram";

export const metadata = { title: "Telegram · Settings · Admin Area · BiGit" };
export default function Page() {
  return (
    <AdminArea title="Telegram">
      <TelegramBot />
    </AdminArea>
  );
}

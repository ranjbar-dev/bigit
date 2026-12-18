"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import {
  describeFailure,
  Field,
  Form,
  Panel,
  Retry,
} from "@/features/shared/form";
import { api, ApiFailure, complete, read } from "@/lib/api/client";

const KEY = ["admin", "telegram"];
export const botFields = z.object({
  token: z
    .string()
    .trim()
    .regex(
      /^\d{5,20}:[A-Za-z0-9_-]{30,100}$/,
      "Paste the whole token from BotFather, such as 123456789:AAF….",
    ),
});

function describe(error: unknown) {
  if (error instanceof ApiFailure && error.status === 400)
    return "Telegram doesn’t accept this token. Copy it again from BotFather.";
  if (error instanceof ApiFailure && error.status === 502)
    return "BiGit couldn’t reach Telegram. Check that the server can open https://api.telegram.org, then try again.";
  return describeFailure(error);
}

/** Admin > Settings > Telegram: the bot that sends notifications. */
export function TelegramBot() {
  const client = useQueryClient();
  const bot = useQuery({
    queryKey: KEY,
    queryFn: () => read(api.GET("/api/v1/admin/telegram")),
  });
  const remove = useMutation({
    mutationFn: () => complete(api.DELETE("/api/v1/admin/telegram")),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: KEY });
      toast.success("Telegram bot removed");
    },
    onError: (error) => {
      toast.error("The bot wasn’t removed. " + describeFailure(error));
    },
  });
  if (bot.isPending) return <Loading />;
  if (bot.isError) return <Retry error={bot.error} refetch={bot.refetch} />;
  const { username, connected_accounts: accounts } = bot.data;
  return (
    <div className="grid max-w-3xl gap-6">
      {username && (
        <Panel className="flex flex-wrap items-center justify-between gap-4">
          <div className="grid gap-1">
            <h2 className="font-semibold">@{username}</h2>
            <p className="text-muted">
              {accounts === 1
                ? "1 user is connected."
                : String(accounts) + " users are connected."}
            </p>
          </div>
          <Button
            variant="outline"
            pending={remove.isPending}
            onClick={() => {
              if (
                window.confirm(
                  "Remove the bot @" +
                    username +
                    "? Nobody receives Telegram notifications until you add it again.",
                )
              )
                remove.mutate();
            }}
          >
            Remove bot
          </Button>
        </Panel>
      )}
      <Panel className="grid gap-5">
        <div className="grid gap-2">
          <h2 className="font-semibold">
            {username ? "Replace the bot or its token" : "Add a Telegram bot"}
          </h2>
          <ol className="list-decimal space-y-1 pl-5 text-muted">
            <li>
              In Telegram, open <strong>@BotFather</strong> and send{" "}
              <code>/newbot</code>.
            </li>
            <li>Choose a name and a username for the bot.</li>
            <li>Paste the token BotFather gives you here.</li>
          </ol>
          <p className="text-xs text-muted">
            Use a bot that nothing else uses. With a different bot, users have
            to connect their accounts again. Project, branch and job names and
            issue and merge request titles are sent through Telegram’s servers.
          </p>
        </div>
        <Form
          submit={username ? "Replace token" : "Add bot"}
          className="justify-items-start [&>*]:w-full [&>button]:w-auto"
          describe={describe}
          onSave={async (fields) => {
            const body = botFields.parse(fields);
            const saved = await read(
              api.PUT("/api/v1/admin/telegram", { body }),
            );
            client.setQueryData(KEY, saved);
            toast.success("Telegram bot @" + (saved.username ?? "") + " saved");
          }}
        >
          <Field
            label="Bot token"
            hint="Stored encrypted. It is never shown again."
          >
            <Input
              name="token"
              type="password"
              required
              maxLength={130}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
        </Form>
      </Panel>
    </div>
  );
}

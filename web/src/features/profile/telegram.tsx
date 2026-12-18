"use client";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink, Send } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Loading } from "@/components/ui/spinner";
import {
  Alert,
  describeFailure,
  Form,
  Panel,
  Retry,
  Section,
} from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { api, complete, read, type Models } from "@/lib/api/client";

export const TELEGRAM_KEY = ["telegram"];
type Settings = Models["TelegramSettings"];
type Account = Models["TelegramAccount"];

const SCOPES = [
  {
    value: "own",
    label: "Only mine",
    description: "Your own pushes, and the pipelines and jobs you started.",
  },
  {
    value: "projects",
    label: "Everything in my projects",
    description:
      "Also other people’s, in every project you’re a member of, except projects whose notification level is Disabled.",
  },
] as const;

/** The catalogue split under its headings, in the server's order. */
export function eventGroups(events: Settings["available_events"]) {
  const groups = new Map<string, Settings["available_events"]>();
  for (const event of events)
    groups.set(event.group, [...(groups.get(event.group) ?? []), event]);
  return [...groups];
}

/** User settings > Telegram. */
export function TelegramSettings() {
  // While a link is open, look for the connection in case live updates are off.
  const [link, setLink] = useState<Models["TelegramLink"]>();
  const settings = useQuery({
    queryKey: TELEGRAM_KEY,
    queryFn: () => read(api.GET("/api/v1/user/telegram")),
    refetchInterval: (query) =>
      link && !query.state.data?.account?.reachable ? 3000 : false,
  });
  const data = settings.data;
  return (
    <Section
      title="Telegram"
      description="Get BiGit notifications as Telegram messages, next to your email notifications."
    >
      {settings.isPending ? (
        <Loading />
      ) : settings.isError ? (
        <Retry error={settings.error} refetch={settings.refetch} />
      ) : !data?.bot_username ? (
        <Panel>
          <p>
            Telegram notifications aren’t set up on this BiGit instance yet. An
            administrator can add a bot in the Admin area under{" "}
            <strong>Settings › Telegram</strong>.
          </p>
        </Panel>
      ) : (
        <>
          {data.account && (
            <Connected
              account={data.account}
              onDisconnect={() => {
                setLink(undefined);
              }}
            />
          )}
          {!data.account?.reachable && (
            <Connect
              bot={data.bot_username}
              again={Boolean(data.account)}
              link={link}
              onLink={setLink}
            />
          )}
          {data.account && (
            <Preferences
              key={data.account.connected_at}
              account={data.account}
              events={data.available_events}
            />
          )}
        </>
      )}
    </Section>
  );
}

function Connect({
  bot,
  again,
  link,
  onLink,
}: {
  bot: string;
  again: boolean;
  link?: Models["TelegramLink"];
  onLink: (link: Models["TelegramLink"]) => void;
}) {
  const hydrated = useHydrated();
  const create = useMutation({
    mutationFn: () => read(api.POST("/api/v1/user/telegram/link")),
    onSuccess: onLink,
  });
  return (
    <Panel className="grid justify-items-start gap-4">
      <div className="grid gap-1.5">
        <h2 className="text-base font-semibold">
          {again ? "Connect again" : "Connect your Telegram account"}
        </h2>
        <p className="text-muted">
          {again
            ? "BiGit can’t reach this Telegram chat any more, because the bot was blocked or replaced. Connect again to keep receiving notifications. Your choices are kept."
            : "BiGit creates a personal link that opens @" +
              bot +
              " in Telegram. Press Start there to connect your account."}
        </p>
      </div>
      {create.isError && <Alert>{describeFailure(create.error)}</Alert>}
      {link ? (
        <div className="grid gap-3" role="status">
          <div className="flex flex-wrap items-center gap-3">
            <Button asChild>
              <a href={link.url} target="_blank" rel="noopener noreferrer">
                <ExternalLink aria-hidden="true" />
                Open Telegram
              </a>
            </Button>
            <Button
              variant="outline"
              pending={create.isPending}
              onClick={() => {
                create.mutate();
              }}
            >
              Create a new link
            </Button>
          </div>
          <p className="text-xs text-muted">
            Press <strong>Start</strong> in Telegram. This page updates when
            you’re connected. The link works once, for 10 minutes. Don’t share
            it: whoever opens it receives your notifications.
          </p>
        </div>
      ) : (
        <Button
          disabled={!hydrated}
          pending={create.isPending}
          onClick={() => {
            create.mutate();
          }}
        >
          <Send aria-hidden="true" />
          Connect Telegram
        </Button>
      )}
    </Panel>
  );
}

function Connected({
  account,
  onDisconnect,
}: {
  account: Account;
  onDisconnect: () => void;
}) {
  const client = useQueryClient();
  const test = useMutation({
    mutationFn: () => complete(api.POST("/api/v1/user/telegram/test")),
    onSuccess: () => {
      toast.success("Test message sent. Check Telegram.");
    },
    onError: (error) => {
      toast.error("The test wasn’t sent. " + describeFailure(error));
    },
  });
  const disconnect = useMutation({
    mutationFn: () => complete(api.DELETE("/api/v1/user/telegram")),
    onSuccess: async () => {
      onDisconnect();
      await client.invalidateQueries({ queryKey: TELEGRAM_KEY });
      toast.success("Telegram disconnected");
    },
    onError: (error) => {
      toast.error("Telegram wasn’t disconnected. " + describeFailure(error));
    },
  });
  return (
    <Panel className="flex flex-wrap items-center justify-between gap-4">
      <div className="grid min-w-0 gap-1">
        <h2 className="text-base font-semibold">
          {account.reachable ? "Connected" : "Not reachable"}
        </h2>
        <p className="wrap-anywhere text-muted">
          {account.name || "Telegram user"}
          {account.username && " (@" + account.username + ")"}
        </p>
      </div>
      <div className="flex flex-wrap gap-2">
        {account.reachable && (
          <Button
            variant="outline"
            pending={test.isPending}
            onClick={() => {
              test.mutate();
            }}
          >
            Send a test message
          </Button>
        )}
        <Button
          variant="outline"
          pending={disconnect.isPending}
          onClick={() => {
            if (
              window.confirm(
                "Disconnect Telegram? You’ll stop receiving messages, and your choices on this page are deleted.",
              )
            )
              disconnect.mutate();
          }}
        >
          Disconnect
        </Button>
      </div>
    </Panel>
  );
}

function Preferences({
  account,
  events,
}: {
  account: Account;
  events: Settings["available_events"];
}) {
  const client = useQueryClient();
  const [on, setOn] = useState(() => new Set(account.events));
  const [scope, setScope] = useState(account.scope);
  const set = (keys: string[], value: boolean) => {
    setOn((before) => {
      const next = new Set(before);
      for (const key of keys)
        if (value) next.add(key);
        else next.delete(key);
      return next;
    });
  };
  return (
    <Panel>
      <Form
        submit="Save changes"
        className="justify-items-start gap-6 [&>*]:w-full [&>button]:w-auto"
        onSave={async () => {
          client.setQueryData(
            TELEGRAM_KEY,
            await read(
              api.PUT("/api/v1/user/telegram", {
                body: { events: [...on], scope },
              }),
            ),
          );
          toast.success("Telegram notifications saved");
        }}
      >
        <fieldset className="grid gap-2">
          <legend className="mb-2 text-base font-semibold">
            Whose pushes, pipelines and jobs
          </legend>
          {SCOPES.map(({ value, label, description }) => (
            <label
              key={value}
              className="flex cursor-pointer items-start gap-3 rounded-lg border border-line p-3 has-[:checked]:border-indigo-600 has-[:checked]:bg-indigo-50 dark:has-[:checked]:border-indigo-400 dark:has-[:checked]:bg-indigo-400/10"
            >
              <input
                type="radio"
                name="scope"
                value={value}
                checked={scope === value}
                onChange={() => {
                  setScope(value);
                }}
                className="mt-0.5 size-4 shrink-0 accent-indigo-600"
              />
              <span className="grid gap-0.5">
                <span className="font-medium">{label}</span>
                <span className="text-xs text-muted">{description}</span>
              </span>
            </label>
          ))}
          <p className="text-xs text-muted">
            Issues, merge requests and mentions follow your notification levels,
            like email.
          </p>
        </fieldset>
        <div className="grid gap-6 md:grid-cols-2">
          {eventGroups(events).map(([group, items]) => {
            const keys = items.map((item) => item.key);
            const all = keys.every((key) => on.has(key));
            return (
              <fieldset key={group} className="grid content-start gap-2">
                <legend className="mb-2 text-base font-semibold">
                  {group}
                </legend>
                {items.map(({ key, label }) => (
                  <label
                    key={key}
                    className="flex min-h-6 cursor-pointer items-start gap-3"
                  >
                    <input
                      type="checkbox"
                      checked={on.has(key)}
                      onChange={(event) => {
                        set([key], event.currentTarget.checked);
                      }}
                      className="mt-0.5 size-4 shrink-0 accent-indigo-600"
                    />
                    {label}
                  </label>
                ))}
                {items.length > 1 && (
                  <button
                    type="button"
                    className="min-h-6 cursor-pointer justify-self-start text-xs text-accent underline"
                    aria-label={
                      (all ? "Turn off all: " : "Turn on all: ") + group
                    }
                    onClick={() => {
                      set(keys, !all);
                    }}
                  >
                    {all ? "Turn off all" : "Turn on all"}
                  </button>
                )}
              </fieldset>
            );
          })}
        </div>
      </Form>
    </Panel>
  );
}

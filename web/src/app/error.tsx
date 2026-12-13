"use client";
import { Button } from "@/components/ui/button";
export default function ErrorView({ reset }: { reset: () => void }) {
  return (
    <section role="alert">
      <h1 className="mb-4">This page couldn’t load.</h1>
      <Button onClick={reset}>Try again</Button>
    </section>
  );
}

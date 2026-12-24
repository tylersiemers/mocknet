import type { Metadata } from "next";
import { Suspense } from "react";

import { ProfileEditor } from "@/components/profile-editor";

export const metadata: Metadata = { title: "Edit profile" };

export default function Page() {
  return (
    <Suspense>
      <ProfileEditor />
    </Suspense>
  );
}

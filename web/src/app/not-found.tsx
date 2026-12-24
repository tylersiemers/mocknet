import Link from "next/link";

export default function NotFound() {
  return (
    <div className="p-10 text-center">
      <h1 className="text-xl font-semibold">There is nothing here</h1>
      <Link href="/" className="mt-2 inline-block text-accent underline">
        Go to the dashboard
      </Link>
    </div>
  );
}

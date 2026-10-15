export function Field({ label, value, onChange, placeholder, type = "text", password = false, step }: {
  label: string;
  value: string | number | boolean | null;
  onChange: (v: string) => void;
  placeholder?: string;
  type?: string;
  password?: boolean;
  step?: string;
}) {
  const displayValue = value === null || value === undefined ? "" : String(value);
  return (
    <div>
      <label className="block text-xs text-[var(--fg-muted)] mb-1">{label}</label>
      <input
        type={password ? "password" : type}
        step={step}
        value={displayValue}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
      />
    </div>
  );
}

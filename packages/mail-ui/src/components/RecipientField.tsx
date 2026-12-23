// Tokenized recipient field: removable chips plus a live input for typing new ones. The
// behaviour is useRecipientField's.
import { IconButton, Input } from "@rightkit/react-shell/react";
import { useRecipientField, type RecipientFieldOptions } from "../models/useRecipientField.js";

export function RecipientField({
  placeholder,
  children,
  ...options
}: RecipientFieldOptions & {
  placeholder?: string;
  children?: React.ReactNode;
}) {
  const { chips, focus, inputProps } = useRecipientField(options);

  return (
    <div className="recip-chips" onClick={focus}>
      {chips.map((chip) => (
        <span className="recip-chip" key={chip.key}>
          {chip.address}
          <IconButton label={`Remove ${chip.address}`}
            className="recip-chip-x"
            aria-label={`Remove ${chip.address}`}
            onMouseDown={chip.remove}
          >
            &times;
          </IconButton>
        </span>
      ))}
      <Input
        {...inputProps}
        className="recip-input"
        placeholder={chips.length === 0 ? placeholder : undefined}
      />
      {children}
    </div>
  );
}

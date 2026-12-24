/** Date text for a time in Unix seconds, in the page's locale and time zone. */
export const formatUnixDateTime = (unix: number): string => new Date(unix * 1000).toLocaleString();

/** The date alone. */
export const formatUnixDate = (unix: number): string => new Date(unix * 1000).toLocaleDateString();

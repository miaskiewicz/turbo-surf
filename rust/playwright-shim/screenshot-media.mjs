const values = {
  colorScheme: ["dark", "light", "no-preference"],
  forcedColors: ["active", "none"],
  reducedMotion: ["reduce", "no-preference"],
};

export function validateMediaOptions(options) {
  if (!options || typeof options !== "object" || Array.isArray(options))
    throw new Error("media options must be an object");
  for (const [key, allowed] of Object.entries(values)) {
    const value = options[key];
    if (value !== undefined && value !== null && !allowed.includes(value))
      throw new Error(`Invalid ${key}`);
  }
  return options;
}

// Null restores host state; undefined inherits the context option.
export function screenshotMediaOptions(context, media = {}) {
  return {
    colorScheme: media.colorScheme === undefined ? context._colorScheme : media.colorScheme,
    forcedColors: media.forcedColors === undefined ? context._forcedColors : media.forcedColors,
  };
}

export function configurePageMedia(page, options) {
  validateMediaOptions(options);
  const previous = page._media;
  page._media = { ...page._media, ...options };
  try {
    page._configureNative();
  } catch (error) {
    page._media = previous;
    throw error;
  }
}

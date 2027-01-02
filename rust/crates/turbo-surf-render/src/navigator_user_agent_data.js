const requested = __pick("userAgentData", {});
if (requested === null || typeof requested !== "object" || Array.isArray(requested)) {
  throw new TypeError("Fingerprint userAgentData must be an object");
}
const pick = (key, fallback) => (requested[key] !== undefined ? requested[key] : fallback);
// JSON overrides change backing values, never the native method contract.
const data = {
  brands: pick("brands", __brands),
  mobile: pick("mobile", false),
  platform: pick("platform", __uaPlatform),
  getHighEntropyValues: async (hints) => {
    const values = {
      architecture: pick("architecture", __pick("architecture", "arm")),
      bitness: pick("bitness", "64"),
      model: pick("model", ""),
      wow64: pick("wow64", false),
      platform: data.platform,
      platformVersion: pick("platformVersion", __pick("platformVersion", "15.0.0")),
      uaFullVersion: pick("uaFullVersion", __fullVersion),
      mobile: data.mobile,
      brands: data.brands,
      fullVersionList: pick("fullVersionList", __fullBrands),
      formFactors: pick("formFactors", ["Desktop"]),
    };
    const result = { brands: values.brands, mobile: values.mobile, platform: values.platform };
    for (const key of hints)
      if (Object.prototype.hasOwnProperty.call(values, key)) result[key] = values[key];
    return result;
  },
};

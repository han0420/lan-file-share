/** @type {import('tailwindcss').Config} */
module.exports = {
  content: ["./public/agent.html", "./public/agent.js"],
  corePlugins: { preflight: false },
  theme: {
    extend: {
      colors: {
        ink: "#1d1d1f",
        ink2: "#35353a",
        muted: "#6e6e73",
        line: "#e5e5ea",
        lineStrong: "#d2d2d7",
        paper: "#f5f5f7",
        surface: "#ffffff",
        accent: "#0071e3",
        accentSoft: "rgba(0, 113, 227, 0.10)",
        danger: "#d70015",
      },
      borderRadius: { control: "10px", card: "14px", dialog: "18px" },
      boxShadow: {
        panel: "0 1px 2px rgba(0,0,0,.04), 0 8px 24px rgba(0,0,0,.05)",
        modal: "0 28px 80px rgba(0,0,0,.22)",
      },
    },
  },
  plugins: [],
};

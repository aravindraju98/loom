import idle from "../assets/thinking/orb-idle.png";

/** The resting mark, for when nothing is being worked on: a bubble holding a smaller one. Still. */
export function IdleOrb({ size = 56 }: { size?: number }) {
  return <img class="idle-orb" src={idle} alt="" width={size} height={size} draggable={false} aria-hidden="true" />;
}

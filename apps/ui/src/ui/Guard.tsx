// Keeps a part that cannot be drawn from taking the whole window with it, as React does otherwise.
import { CircleAlert } from "lucide-react";
import { Component, type ReactNode } from "react";
import { describeError } from "../store";

interface Props {
  /** What is missing then, such as "This chat". */
  what: string;
  /** What is drawn. If it changes, it is tried again. */
  of?: unknown;
  children: ReactNode;
}

export class Guard extends Component<Props, { problem: string | null }> {
  override state = { problem: null };

  static getDerivedStateFromError(error: unknown) {
    return { problem: describeError(error) };
  }

  override componentDidUpdate(before: Props) {
    if (this.state.problem !== null && before.of !== this.props.of) this.retry();
  }

  retry = () => this.setState({ problem: null });

  override render() {
    if (this.state.problem === null) return this.props.children;
    return (
      <div className="notice error broken" role="alert">
        <CircleAlert size={15} />
        <span>
          {this.props.what} cannot be shown: {this.state.problem}
        </span>
        <button type="button" onClick={this.retry}>
          Try again
        </button>
      </div>
    );
  }
}

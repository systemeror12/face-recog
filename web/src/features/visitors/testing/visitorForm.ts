import { screen } from "@testing-library/react";
import type { UserEvent } from "@testing-library/user-event";

export const searchField = () => screen.getByLabelText("Visitor name or contact number");
export const contactField = () => screen.getByLabelText("Contact number");

export async function fillVisitor(user: UserEvent, contact = "09171234567") {
  await user.type(screen.getByLabelText("Given name"), "Cara");
  await user.type(screen.getByLabelText("Family name"), "Reyes");
  await user.clear(contactField());
  await user.type(contactField(), contact);
  await user.click(screen.getByRole("radio", { name: "Adult, 18 or older" }));
}

export async function fillVisit(user: UserEvent, pass = "V-014") {
  await user.type(screen.getByLabelText("Purpose of the visit"), "Enrollment inquiry");
  await user.type(screen.getByLabelText("Person or office to visit"), "Registrar office");
  await user.type(screen.getByLabelText("Pass No."), pass);
}

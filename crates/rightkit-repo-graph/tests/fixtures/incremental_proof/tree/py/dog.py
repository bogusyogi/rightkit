from base import Animal, helper


class Dog(Animal):
    def speak(self):
        return helper("woof")


def test_dog_speaks():
    assert Dog().speak() == "woof"
